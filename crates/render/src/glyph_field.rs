//! Bounded immutable sampled-glyph distance fields and canonical animated shading metadata.

mod edt;
#[cfg(test)]
mod tests;

use crate::text_layout::TextLayoutSnapshot;
use crate::{Affine, GlyphBitmap, RenderError};
use rve_scene::{EvaluatedGlyphField, GlyphField, GlyphFieldOperation};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, OnceLock};

pub(super) const MAX_NATIVE_SAMPLES: usize = 1_048_576;
pub(super) const MAX_NATIVE_SAMPLE_VISITS: u64 = 4_194_304;
pub(super) const MAX_GLYPH_PIXEL_VISITS: u64 = 16_777_216;
const MAX_AXIS: u32 = 2048;
const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;
const MAX_MODEL_WORK: u64 = 1_000_000_000;
const LINE_SCRATCH_RESERVE: usize = 64 * 1024;
const ARC_OVERHEAD: usize = 2 * std::mem::size_of::<usize>();
const IDENTITY: [f32; 6] = [1., 0., 0., 1., 0., 0.];

pub(super) struct GlyphDistanceGrid {
    pub values: Vec<f32>,
    pub size: [u32; 2],
    pub texel_size: f32,
    native_texel_size: f64,
    pub range: f32,
    // Local coordinate of scalar sample[0,0], kept in f64 only during common rebasing.
    pub origin: [f64; 2],
    pub empty: bool,
    pub native_samples: usize,
    pub glyph_visits: usize,
    pub glyph_count: usize,
    pub prepare_work: u64,
    identity: OnceLock<[u8; 32]>,
}

impl GlyphDistanceGrid {
    pub fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + ARC_OVERHEAD + self.values.capacity() * 4
    }

    pub fn digest(&self) -> [u8; 32] {
        // Numeric grids are immutable; repeated dynamic identities need not scan their scalar plane.
        *self.identity.get_or_init(|| {
            let mut hash = blake3::Hasher::new();
            hash.update(b"rve-glyph-distance-grid-v1");
            for value in self.size {
                hash.update(&value.to_le_bytes());
            }
            for value in [self.texel_size, self.range] {
                hash.update(&value.to_bits().to_le_bytes());
            }
            for value in self.origin {
                hash.update(&value.to_bits().to_le_bytes());
            }
            hash.update(&[u8::from(self.empty)]);
            for value in &self.values {
                hash.update(&value.to_bits().to_le_bytes());
            }
            *hash.finalize().as_bytes()
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct GlyphBlob {
    pub center: [f32; 2],
    pub radius: f32,
}

pub(super) struct PreparedGlyphField {
    pub grid: Arc<GlyphDistanceGrid>,
    // Both coefficient arrays are a,b,c,d,tx,ty; grid mapping is already origin-adjusted/divided.
    pub device_to_grid: [f32; 6],
    pub device_to_local: [f32; 6],
    pub blobs: Vec<GlyphBlob>,
    pub operation: u32,
    pub smoothness: f32,
    pub soft_edge: f32,
    pub target_size: [u32; 2],
    pub prepare_work: u64,
    pub raster_work: u64,
}

impl PreparedGlyphField {
    pub fn capacity_bytes(&self) -> usize {
        // Native scalar ownership is deduplicated independently by the prepared exposure.
        std::mem::size_of::<Self>()
            + ARC_OVERHEAD
            + self.blobs.capacity() * std::mem::size_of::<GlyphBlob>()
    }

    pub fn digest(&self) -> String {
        digest_metadata(
            &self.grid,
            self.device_to_grid,
            self.device_to_local,
            &self.blobs,
            self.operation,
            self.smoothness,
            self.soft_edge,
            self.target_size,
        )
    }

    pub fn pixel(&self, x: u32, y: u32) -> [f32; 4] {
        if x >= self.target_size[0] || y >= self.target_size[1] {
            return [0.; 4];
        }
        let mut coverage = 0.;
        for [dx, dy] in [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]] {
            let sx = x as f32 + dx;
            let sy = y as f32 + dy;
            let mut distance = sample_grid(&self.grid, map(self.device_to_grid, sx, sy));
            if let Some((first, rest)) = self.blobs.split_first() {
                let local = map(self.device_to_local, sx, sy);
                let mut circles = circle_distance(*first, local);
                for blob in rest {
                    circles = smooth_min(circles, circle_distance(*blob, local), self.smoothness);
                }
                distance = if self.operation == 0 {
                    smooth_min(distance, circles, self.smoothness)
                } else {
                    -smooth_min(-distance, -circles, self.smoothness)
                };
            }
            coverage += if self.soft_edge == 0. {
                if distance <= 0. { 1. } else { 0. }
            } else {
                (0.5 - distance / self.soft_edge).clamp(0., 1.)
            };
        }
        [coverage * 0.25; 4]
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn from_test_parts(
        values: Vec<f32>,
        size: [u32; 2],
        range: f32,
        texel_size: f32,
        empty: bool,
        device_to_grid: [f32; 6],
        device_to_local: [f32; 6],
        blobs: Vec<GlyphBlob>,
        operation: u32,
        smoothness: f32,
        soft_edge: f32,
        target_size: [u32; 2],
    ) -> Self {
        assert_eq!(values.len(), size[0] as usize * size[1] as usize);
        let native_samples = values.len();
        let prepare_work = 64 * native_samples as u64;
        let raster_work = raster_work(target_size, blobs.len()).unwrap();
        Self {
            grid: Arc::new(GlyphDistanceGrid {
                values,
                size,
                texel_size,
                native_texel_size: f64::from(texel_size),
                range,
                origin: [0.; 2],
                empty,
                native_samples,
                glyph_visits: 0,
                glyph_count: 0,
                prepare_work,
                identity: OnceLock::new(),
            }),
            device_to_grid,
            device_to_local,
            blobs,
            operation,
            smoothness,
            soft_edge,
            target_size,
            prepare_work,
            raster_work,
        }
    }
}

fn map(matrix: [f32; 6], x: f32, y: f32) -> [f32; 2] {
    [
        matrix[0] * x + matrix[2] * y + matrix[4],
        matrix[1] * x + matrix[3] * y + matrix[5],
    ]
}

fn circle_distance(blob: GlyphBlob, local: [f32; 2]) -> f32 {
    let x = local[0] - blob.center[0];
    let y = local[1] - blob.center[1];
    (x * x + y * y).sqrt() - blob.radius
}

fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    if k == 0. {
        a.min(b)
    } else {
        let h = (1. - (a - b).abs() / k).max(0.);
        a.min(b) - 0.25 * k * h * h
    }
}

fn sample_grid(grid: &GlyphDistanceGrid, point: [f32; 2]) -> f32 {
    if grid.empty
        || point[0] < 0.
        || point[1] < 0.
        || point[0] > (grid.size[0] - 1) as f32
        || point[1] > (grid.size[1] - 1) as f32
    {
        return grid.range;
    }
    let x = point[0].floor() as usize;
    let y = point[1].floor() as usize;
    let width = grid.size[0] as usize;
    let x1 = (x + 1).min(width - 1);
    let y1 = (y + 1).min(grid.size[1] as usize - 1);
    let fx = point[0] - x as f32;
    let fy = point[1] - y as f32;
    let a = grid.values[y * width + x];
    let b = grid.values[y * width + x1];
    let c = grid.values[y1 * width + x];
    let d = grid.values[y1 * width + x1];
    let top = a + (b - a) * fx;
    let bottom = c + (d - c) * fx;
    top + (bottom - top) * fy
}

#[allow(clippy::too_many_arguments)]
fn digest_metadata(
    grid: &GlyphDistanceGrid,
    device_to_grid: [f32; 6],
    device_to_local: [f32; 6],
    blobs: &[GlyphBlob],
    operation: u32,
    smoothness: f32,
    soft_edge: f32,
    target_size: [u32; 2],
) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-glyph-field-prepared-v1");
    hash.update(&grid.digest());
    for value in target_size {
        hash.update(&value.to_le_bytes());
    }
    for value in device_to_grid.into_iter().chain(device_to_local) {
        hash.update(&value.to_bits().to_le_bytes());
    }
    hash.update(&operation.to_le_bytes());
    for value in [smoothness, soft_edge] {
        hash.update(&value.to_bits().to_le_bytes());
    }
    hash.update(&(blobs.len() as u32).to_le_bytes());
    for blob in blobs {
        for value in [blob.center[0], blob.center[1], blob.radius] {
            hash.update(&value.to_bits().to_le_bytes());
        }
    }
    hash.finalize().to_hex().to_string()
}

fn limit() -> RenderError {
    RenderError::ResourceLimit("glyph field native work or owned bytes")
}

fn add(values: &[usize]) -> Result<usize, RenderError> {
    values.iter().try_fold(0usize, |sum, value| {
        sum.checked_add(*value).ok_or_else(limit)
    })
}

fn filled<T: Clone>(length: usize, value: T) -> Result<Vec<T>, RenderError> {
    let mut result = Vec::new();
    result.try_reserve_exact(length).map_err(|_| limit())?;
    result.resize(length, value);
    Ok(result)
}

fn validate_field(field: &GlyphField) -> Result<(), RenderError> {
    let source = &field.glyph;
    if !(0.5..=4.).contains(&source.texel_size)
        || !(2. ..=128.).contains(&source.distance_range)
        || source.alpha_threshold == 0
        || !(0. ..=128.).contains(&field.smoothness)
        || !(0. ..=64.).contains(&field.soft_edge)
        || source.distance_range < field.smoothness + field.soft_edge * 0.5 + 2. * source.texel_size
        || field.blobs.len() > 32
    {
        return Err(RenderError::GlyphFieldDynamicRange);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct GlyphSourceAdmission {
    pub native_samples: usize,
    pub glyph_visits: usize,
    pub glyph_count: usize,
    pub prepare_work: u64,
}

struct GridPlan {
    crop: [i64; 2],
    size: [u32; 2],
    origin: [f64; 2],
    admission: GlyphSourceAdmission,
    construction_bytes: usize,
}

// Admit every declared source without building a mask or EDT, including inactive definitions.
pub(super) fn admit_source(
    field: &GlyphField,
    layout: &TextLayoutSnapshot,
) -> Result<GlyphSourceAdmission, RenderError> {
    Ok(GridPlan::new(field, layout)?.admission)
}

impl GridPlan {
    fn new(field: &GlyphField, layout: &TextLayoutSnapshot) -> Result<Self, RenderError> {
        validate_field(field)?;
        let mut minimum = [f64::INFINITY; 2];
        let mut maximum = [f64::NEG_INFINITY; 2];
        for bitmap in layout
            .glyphs
            .iter()
            .filter_map(|glyph| glyph.bitmap.as_ref())
        {
            minimum[0] = minimum[0].min((bitmap.x - 1.).floor());
            minimum[1] = minimum[1].min((bitmap.y - 1.).floor());
            maximum[0] = maximum[0].max((bitmap.x + f64::from(bitmap.width) + 1.).ceil());
            maximum[1] = maximum[1].max((bitmap.y + f64::from(bitmap.height) + 1.).ceil());
        }
        let has_bitmap = minimum[0].is_finite();
        let padding = (field.glyph.distance_range / field.glyph.texel_size).ceil() as i64 + 2;
        let (mut crop, mut size) = ([0_i64; 2], [1_u32; 2]);
        if has_bitmap {
            for axis in 0..2 {
                if !minimum[axis].is_finite()
                    || !maximum[axis].is_finite()
                    || minimum[axis] <= i64::MIN as f64 + 1024.
                    || maximum[axis] >= i64::MAX as f64 - 1024.
                {
                    return Err(RenderError::GlyphFieldDynamicRange);
                }
                crop[axis] = (minimum[axis] as i64)
                    .checked_sub(padding)
                    .ok_or_else(limit)?;
                let end = (maximum[axis] as i64)
                    .checked_add(padding)
                    .ok_or_else(limit)?;
                let extent = end.checked_sub(crop[axis]).ok_or_else(limit)?;
                size[axis] = u32::try_from(extent).map_err(|_| limit())?;
                if size[axis] == 0 || size[axis] > MAX_AXIS {
                    return Err(limit());
                }
            }
        }
        let native_samples = (size[0] as usize)
            .checked_mul(size[1] as usize)
            .filter(|count| *count <= MAX_NATIVE_SAMPLES)
            .ok_or_else(limit)?;
        let mut glyph_visits = 0usize;
        for bitmap in layout
            .glyphs
            .iter()
            .filter_map(|glyph| glyph.bitmap.as_ref())
        {
            let [left, top, right, bottom] = footprint(bitmap, crop, size);
            glyph_visits = glyph_visits
                .checked_add((right - left) as usize * (bottom - top) as usize)
                .filter(|count| *count as u64 <= MAX_GLYPH_PIXEL_VISITS)
                .ok_or_else(limit)?;
        }
        let glyph_count = layout.glyphs.len();
        let prepare_work = (native_samples as u64)
            .checked_mul(64)
            .and_then(|work| work.checked_add((glyph_visits as u64).checked_mul(64)?))
            .and_then(|work| work.checked_add((glyph_count as u64).checked_mul(1024)?))
            .filter(|work| *work <= MAX_MODEL_WORK)
            .ok_or_else(limit)?;
        let construction_bytes = native_samples
            .checked_mul(17)
            .and_then(|bytes| bytes.checked_add(LINE_SCRATCH_RESERVE))
            .and_then(|bytes| {
                bytes.checked_add(std::mem::size_of::<GlyphDistanceGrid>() + ARC_OVERHEAD)
            })
            .ok_or_else(limit)?;
        Ok(Self {
            crop,
            size,
            origin: [
                (crop[0] as f64 + 0.5) * field.glyph.texel_size,
                (crop[1] as f64 + 0.5) * field.glyph.texel_size,
            ],
            admission: GlyphSourceAdmission {
                native_samples,
                glyph_visits,
                glyph_count,
                prepare_work,
            },
            construction_bytes,
        })
    }
}

fn footprint(bitmap: &GlyphBitmap, crop: [i64; 2], size: [u32; 2]) -> [u32; 4] {
    // Match the existing neutral glyph sampler's translated bitmap footprint exactly.
    let left = ((bitmap.x - 1.) - crop[0] as f64)
        .floor()
        .clamp(0., f64::from(size[0])) as u32;
    let top = ((bitmap.y - 1.) - crop[1] as f64)
        .floor()
        .clamp(0., f64::from(size[1])) as u32;
    let right = ((bitmap.x + f64::from(bitmap.width) + 1.) - crop[0] as f64)
        .ceil()
        .clamp(0., f64::from(size[0])) as u32;
    let bottom = ((bitmap.y + f64::from(bitmap.height) + 1.) - crop[1] as f64)
        .ceil()
        .clamp(0., f64::from(size[1])) as u32;
    [left, top, right, bottom]
}

fn build_grid(
    field: &GlyphField,
    layout: &TextLayoutSnapshot,
    plan: &GridPlan,
    scratch: &mut edt::EdtScratch,
) -> Result<GlyphDistanceGrid, RenderError> {
    let n = plan.admission.native_samples;
    // Simultaneous full-grid capacities are explicitly reserved as17N before any initialization.
    let mut coverage = filled(n, 0_f32)?;
    let mut seeds = filled(n, false)?;
    let mut foreground = filled(n, 0_u32)?;
    let mut background = filled(n, 0_u32)?;
    let mut values = filled(n, 0_f32)?;
    scratch.reserve(plan.size[0] as usize, plan.size[1] as usize)?;
    let actual = add(&[
        coverage.capacity() * 4,
        seeds.capacity(),
        foreground.capacity() * 4,
        background.capacity() * 4,
        values.capacity() * 4,
        scratch.capacity_bytes(),
        std::mem::size_of::<GlyphDistanceGrid>() + ARC_OVERHEAD,
    ])?;
    if actual > plan.construction_bytes {
        return Err(limit());
    }
    let affine = Affine {
        a: 1.,
        b: 0.,
        c: 0.,
        d: 1.,
        x: -(plan.crop[0] as f64),
        y: -(plan.crop[1] as f64),
    };
    for bitmap in layout
        .glyphs
        .iter()
        .filter_map(|glyph| glyph.bitmap.as_ref())
    {
        crate::composite_glyph_coverage(&mut coverage, plan.size[0], plan.size[1], bitmap, affine);
    }
    // Round completed source-over alpha once; per-glyph thresholding would change overlap geometry.
    for (seed, alpha) in seeds.iter_mut().zip(&coverage) {
        let a8 = (alpha.clamp(0., 1.) * 255.).round() as u8;
        *seed = a8 >= field.glyph.alpha_threshold;
    }
    let range = field.glyph.distance_range as f32;
    let empty = !seeds.iter().any(|seed| *seed);
    let (size, origin, texel_size) = if empty {
        // All post-threshold emptiness shares one constant numeric payload, including thin glyphs.
        drop(values);
        values = filled(1, range)?;
        ([1, 1], [0., 0.], 1.)
    } else {
        let width = plan.size[0] as usize;
        let height = plan.size[1] as usize;
        if (0..width).any(|x| seeds[x] || seeds[(height - 1) * width + x])
            || (0..height).any(|y| seeds[y * width] || seeds[y * width + width - 1])
        {
            return Err(RenderError::GlyphFieldDynamicRange);
        }
        edt::squared_distance_transform(width, height, &seeds, &mut foreground, scratch)?;
        for seed in &mut seeds {
            *seed = !*seed;
        }
        edt::squared_distance_transform(width, height, &seeds, &mut background, scratch)?;
        for ((value, a), b) in values.iter_mut().zip(&foreground).zip(&background) {
            if *a == edt::UNREACHABLE || *b == edt::UNREACHABLE {
                return Err(RenderError::GlyphFieldDynamicRange);
            }
            *value = ((f64::from(*a).sqrt() - f64::from(*b).sqrt()) * field.glyph.texel_size)
                .clamp(-field.glyph.distance_range, field.glyph.distance_range)
                as f32;
        }
        // A scalar border mismatch is a preprocessing error, never a shader sampling workaround.
        if (0..width).any(|x| values[x] != range || values[(height - 1) * width + x] != range)
            || (0..height)
                .any(|y| values[y * width] != range || values[y * width + width - 1] != range)
        {
            return Err(RenderError::GlyphFieldDynamicRange);
        }
        (plan.size, plan.origin, field.glyph.texel_size as f32)
    };
    Ok(GlyphDistanceGrid {
        values,
        size,
        texel_size,
        native_texel_size: if empty { 1. } else { field.glyph.texel_size },
        range,
        origin,
        empty,
        native_samples: plan.admission.native_samples,
        glyph_visits: plan.admission.glyph_visits,
        glyph_count: plan.admission.glyph_count,
        prepare_work: plan.admission.prepare_work,
        identity: OnceLock::new(),
    })
}

pub(super) struct GlyphFieldBudget<'a> {
    pub remaining: usize,
    pub retained_fields: &'a HashSet<usize>,
    pub retained_grids: &'a HashSet<usize>,
    pub remaining_native_samples: u64,
    pub remaining_glyph_visits: u64,
    pub remaining_model_work: u64,
}

struct CachedGrid {
    key: [u8; 32],
    grid: Arc<GlyphDistanceGrid>,
    current: Option<Arc<PreparedGlyphField>>,
}

impl CachedGrid {
    fn capacity_bytes(&self) -> usize {
        self.grid.capacity_bytes()
            + self
                .current
                .as_ref()
                .map_or(0, |field| field.capacity_bytes())
    }
}

pub(super) struct GlyphFieldCache {
    entries: VecDeque<CachedGrid>,
    scratch: edt::EdtScratch,
}

impl Default for GlyphFieldCache {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            scratch: edt::EdtScratch::new(),
        }
    }
}

impl GlyphFieldCache {
    pub fn is_empty(&self) -> bool {
        // The renderer reserve remains after any control or line allocation, even following failure.
        self.entries.capacity() == 0
            && self.scratch.capacity_bytes() == std::mem::size_of::<edt::EdtScratch>()
    }

    fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.entries.capacity() * std::mem::size_of::<CachedGrid>()
            + self.scratch.capacity_bytes()
            + self
                .entries
                .iter()
                .map(CachedGrid::capacity_bytes)
                .sum::<usize>()
    }

    fn make_room(&mut self, bytes: usize) -> Result<(), RenderError> {
        while add(&[self.capacity_bytes(), bytes])? > MAX_CACHE_BYTES {
            self.entries.pop_front().ok_or_else(limit)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get(
        &mut self,
        field: &GlyphField,
        evaluated: &EvaluatedGlyphField,
        layout: &TextLayoutSnapshot,
        affine: Affine,
        target_size: [u32; 2],
        budget: GlyphFieldBudget<'_>,
    ) -> Result<Arc<PreparedGlyphField>, RenderError> {
        validate_field(field)?;
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-glyph-field-source-v1");
        hash.update(&layout.identity);
        hash.update(&field.glyph.texel_size.to_bits().to_le_bytes());
        hash.update(&field.glyph.distance_range.to_bits().to_le_bytes());
        hash.update(&[field.glyph.alpha_threshold]);
        let key = *hash.finalize().as_bytes();
        let raster_work = raster_work(target_size, evaluated.blobs.len())?;
        let mut entry = if let Some(index) = self.entries.iter().position(|entry| entry.key == key)
        {
            self.entries
                .remove(index)
                .expect("observed glyph cache entry")
        } else {
            let plan = GridPlan::new(field, layout)?;
            check_work(plan.admission, raster_work, &budget)?;
            if plan.construction_bytes > budget.remaining {
                return Err(limit());
            }
            if self.entries.capacity() == 0 {
                self.entries
                    .try_reserve_exact(MAX_CACHE_ENTRIES)
                    .map_err(|_| limit())?;
            }
            self.make_room(plan.construction_bytes)?;
            let grid = Arc::new(build_grid(field, layout, &plan, &mut self.scratch)?);
            CachedGrid {
                key,
                grid,
                current: None,
            }
        };
        // Keep a valid immutable cache entry even if this exposure has insufficient remaining room.
        let result = (|| -> Result<Arc<PreparedGlyphField>, RenderError> {
            check_work(
                GlyphSourceAdmission {
                    native_samples: entry.grid.native_samples,
                    glyph_visits: entry.grid.glyph_visits,
                    glyph_count: entry.grid.glyph_count,
                    prepare_work: entry.grid.prepare_work,
                },
                raster_work,
                &budget,
            )?;
            let canonical = Canonical::new(&entry.grid, evaluated, affine, target_size)?;
            let digest = canonical.digest(&entry.grid, target_size);
            if let Some(current) = entry
                .current
                .as_ref()
                .filter(|current| current.digest() == digest)
            {
                check_prepared_budget(current, &budget)?;
                return Ok(Arc::clone(current));
            }
            // Reserve old and new tiny dynamic plans together, preserving the last valid state on error.
            let metadata_bytes = std::mem::size_of::<PreparedGlyphField>()
                + ARC_OVERHEAD
                + canonical.blob_count * std::mem::size_of::<GlyphBlob>();
            let grid_bytes = if budget
                .retained_grids
                .contains(&(Arc::as_ptr(&entry.grid) as usize))
            {
                0
            } else {
                entry.grid.capacity_bytes()
            };
            if add(&[metadata_bytes, grid_bytes])? > budget.remaining {
                return Err(limit());
            }
            self.make_room(add(&[entry.capacity_bytes(), metadata_bytes])?)?;
            let mut blobs = Vec::new();
            blobs
                .try_reserve_exact(canonical.blob_count)
                .map_err(|_| limit())?;
            blobs.extend_from_slice(&canonical.blobs[..canonical.blob_count]);
            let prepared = Arc::new(PreparedGlyphField {
                grid: Arc::clone(&entry.grid),
                device_to_grid: canonical.device_to_grid,
                device_to_local: canonical.device_to_local,
                blobs,
                operation: canonical.operation,
                smoothness: canonical.smoothness,
                soft_edge: canonical.soft_edge,
                target_size,
                prepare_work: entry.grid.prepare_work,
                raster_work,
            });
            check_prepared_budget(&prepared, &budget)?;
            if add(&[
                self.capacity_bytes(),
                entry.capacity_bytes(),
                prepared.capacity_bytes(),
            ])? > MAX_CACHE_BYTES
            {
                return Err(limit());
            }
            entry.current = Some(Arc::clone(&prepared));
            Ok(prepared)
        })();
        while self.entries.len() >= MAX_CACHE_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
        result
    }
}

fn check_prepared_budget(
    field: &Arc<PreparedGlyphField>,
    budget: &GlyphFieldBudget<'_>,
) -> Result<(), RenderError> {
    let metadata = if budget
        .retained_fields
        .contains(&(Arc::as_ptr(field) as usize))
    {
        0
    } else {
        field.capacity_bytes()
    };
    let grid = if budget
        .retained_grids
        .contains(&(Arc::as_ptr(&field.grid) as usize))
    {
        0
    } else {
        field.grid.capacity_bytes()
    };
    if add(&[metadata, grid])? > budget.remaining {
        return Err(limit());
    }
    Ok(())
}

fn check_work(
    source: GlyphSourceAdmission,
    raster: u64,
    budget: &GlyphFieldBudget<'_>,
) -> Result<(), RenderError> {
    if source.native_samples as u64 > budget.remaining_native_samples
        || source.glyph_visits as u64 > budget.remaining_glyph_visits
        || source
            .prepare_work
            .checked_add(raster)
            .is_none_or(|work| work > budget.remaining_model_work.min(MAX_MODEL_WORK))
    {
        return Err(limit());
    }
    Ok(())
}

fn raster_work(target: [u32; 2], blobs: usize) -> Result<u64, RenderError> {
    if target.contains(&0) || blobs > 32 {
        return Err(limit());
    }
    u64::from(target[0])
        .checked_mul(u64::from(target[1]))
        .and_then(|pixels| pixels.checked_mul(4))
        .and_then(|samples| samples.checked_mul(32 + 64 * blobs as u64))
        .filter(|work| *work <= MAX_MODEL_WORK)
        .ok_or_else(limit)
}

struct Canonical {
    device_to_grid: [f32; 6],
    device_to_local: [f32; 6],
    blobs: [GlyphBlob; 32],
    blob_count: usize,
    operation: u32,
    smoothness: f32,
    soft_edge: f32,
}

impl Canonical {
    fn new(
        grid: &GlyphDistanceGrid,
        field: &EvaluatedGlyphField,
        affine: Affine,
        target: [u32; 2],
    ) -> Result<Self, RenderError> {
        if field.blobs.len() > 32
            || !field.smoothness.is_finite()
            || !field.soft_edge.is_finite()
            || !(0. ..=128.).contains(&field.smoothness)
            || !(0. ..=64.).contains(&field.soft_edge)
            || f64::from(grid.range) < field.smoothness + field.soft_edge * 0.5
        {
            return Err(RenderError::GlyphFieldDynamicRange);
        }
        let origin = if grid.empty {
            field.blobs.first().map_or([0.; 2], |blob| blob.center)
        } else {
            grid.origin
        };
        let determinant = affine.determinant();
        if !determinant.is_finite() || determinant == 0. {
            return Err(RenderError::GlyphFieldDynamicRange);
        }
        let inverse = [
            affine.d / determinant,
            -affine.b / determinant,
            -affine.c / determinant,
            affine.a / determinant,
        ];
        let local = [
            inverse[0],
            inverse[1],
            inverse[2],
            inverse[3],
            -inverse[0] * affine.x - inverse[2] * affine.y - origin[0],
            -inverse[1] * affine.x - inverse[3] * affine.y - origin[1],
        ];
        let device_to_local = rounded_matrix(local, target, grid.native_texel_size / 64.)?;
        let device_to_grid = if grid.empty {
            IDENTITY
        } else {
            rounded_matrix(
                local.map(|value| value / grid.native_texel_size),
                target,
                1. / 16.,
            )?
        };
        // A finite squared norm is shared by CPU/WGSL without a backend-dependent normalization step.
        const MAX_LOCAL: f64 = 16_777_216.;
        for [x, y] in [
            [0., 0.],
            [f64::from(target[0]), 0.],
            [0., f64::from(target[1])],
            [f64::from(target[0]), f64::from(target[1])],
        ] {
            let mapped = map(device_to_local, x as f32, y as f32);
            if mapped
                .iter()
                .any(|value| !value.is_finite() || f64::from(*value).abs() > MAX_LOCAL)
            {
                return Err(RenderError::GlyphFieldDynamicRange);
            }
        }
        let mut blobs = [GlyphBlob {
            center: [0.; 2],
            radius: 0.,
        }; 32];
        for (out, blob) in blobs.iter_mut().zip(&field.blobs) {
            let values = [
                blob.center[0] - origin[0],
                blob.center[1] - origin[1],
                blob.radius,
            ];
            if values
                .iter()
                .any(|value| !value.is_finite() || value.abs() > MAX_LOCAL)
                || blob.radius <= 0.
            {
                return Err(RenderError::GlyphFieldDynamicRange);
            }
            *out = GlyphBlob {
                center: [canonical_f32(values[0]), canonical_f32(values[1])],
                radius: canonical_f32(values[2]),
            };
            if out.radius <= 0. {
                return Err(RenderError::GlyphFieldDynamicRange);
            }
            // A large nearly cancelling circle norm must also retain native-cell detail.
            let center_error = (values[0] - f64::from(out.center[0]))
                .abs()
                .hypot((values[1] - f64::from(out.center[1])).abs());
            let radius_error = (values[2] - f64::from(out.radius)).abs();
            let mut max_norm = 0_f64;
            let mut max_coordinate = 0_f64;
            for [x, y] in [
                [0., 0.],
                [f64::from(target[0]), 0.],
                [0., f64::from(target[1])],
                [f64::from(target[0]), f64::from(target[1])],
            ] {
                let px = f64::from(device_to_local[0]) * x
                    + f64::from(device_to_local[2]) * y
                    + f64::from(device_to_local[4]);
                let py = f64::from(device_to_local[1]) * x
                    + f64::from(device_to_local[3]) * y
                    + f64::from(device_to_local[5]);
                max_norm = max_norm
                    .max((px - f64::from(out.center[0])).hypot(py - f64::from(out.center[1])));
                max_coordinate = max_coordinate.max(
                    px.abs()
                        + py.abs()
                        + f64::from(out.center[0]).abs()
                        + f64::from(out.center[1]).abs(),
                );
            }
            let matrix_error = matrix_errors(local, device_to_local, target);
            let coordinate_error = matrix_error[0].hypot(matrix_error[1]) + center_error;
            let u = 2_f64.powi(-24);
            let arithmetic_error = u * max_coordinate + 8. * u * (max_norm + f64::from(out.radius));
            if coordinate_error + radius_error + arithmetic_error > grid.native_texel_size / 16. {
                return Err(RenderError::GlyphFieldDynamicRange);
            }
        }
        let blob_count = field.blobs.len();
        Ok(Self {
            device_to_grid,
            device_to_local,
            blobs,
            blob_count,
            operation: if blob_count == 0 || field.operation == GlyphFieldOperation::Union {
                0
            } else {
                1
            },
            smoothness: if blob_count == 0 {
                0.
            } else {
                canonical_f32(field.smoothness)
            },
            soft_edge: canonical_f32(field.soft_edge),
        })
    }

    fn digest(&self, grid: &GlyphDistanceGrid, target: [u32; 2]) -> String {
        digest_metadata(
            grid,
            self.device_to_grid,
            self.device_to_local,
            &self.blobs[..self.blob_count],
            self.operation,
            self.smoothness,
            self.soft_edge,
            target,
        )
    }
}

fn canonical_f32(value: f64) -> f32 {
    let rounded = value as f32;
    // Eliminate signed zero and subnormals that permitted GPU arithmetic may flush differently.
    if rounded.abs() < f32::MIN_POSITIVE {
        0.
    } else {
        rounded
    }
}

fn rounded_matrix(
    matrix: [f64; 6],
    target: [u32; 2],
    maximum_error: f64,
) -> Result<[f32; 6], RenderError> {
    if matrix.iter().any(|value| !value.is_finite()) {
        return Err(RenderError::GlyphFieldDynamicRange);
    }
    let rounded = matrix.map(canonical_f32);
    if rounded.iter().any(|value| !value.is_finite()) {
        return Err(RenderError::GlyphFieldDynamicRange);
    }
    if matrix_errors(matrix, rounded, target)
        .iter()
        .any(|error| *error > maximum_error)
    {
        return Err(RenderError::GlyphFieldDynamicRange);
    }
    Ok(rounded)
}

fn matrix_errors(matrix: [f64; 6], rounded: [f32; 6], target: [u32; 2]) -> [f64; 2] {
    let u = 2_f64.powi(-24);
    let gamma3 = 3. * u / (1. - 3. * u);
    let mut result = [0.; 2];
    for (axis, [a, b, c]) in [[0, 2, 4], [1, 3, 5]].into_iter().enumerate() {
        let arguments = [f64::from(target[0]), f64::from(target[1]), 1.];
        let indices = [a, b, c];
        let mut rounding = 0.;
        let mut magnitude = 0.;
        for (index, argument) in indices.into_iter().zip(arguments) {
            rounding += (f64::from(rounded[index]) - matrix[index]).abs() * argument;
            magnitude += f64::from(rounded[index]).abs() * argument;
        }
        result[axis] = rounding + gamma3 * magnitude;
    }
    result
}
