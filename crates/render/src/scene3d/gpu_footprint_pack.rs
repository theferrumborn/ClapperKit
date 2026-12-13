//! Bounded host packing of pass-relative mip footprint data for future GPU draws.
// Prepared geometry and any device buffers remain owned and charged by the caller.
use super::prepare::FootprintPreparedScene3d;
use std::mem::size_of;

const MAX_HOST_BYTES: u64 = 128 * 1024 * 1024;
const MAX_WORK: u64 = 1_000_000_000;

// Count only completed packs on the test thread; production has no counter.
#[cfg(test)]
std::thread_local! {
    static TEST_FOOTPRINT_PACK_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn test_footprint_pack_build_count() -> u64 {
    TEST_FOOTPRINT_PACK_BUILDS.with(std::cell::Cell::get)
}
// Draw submission must route untextured ranges away from shaders that dereference planes.
pub(super) const NO_PLANE: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PackError3d {
    Budget,
    Arithmetic,
    Mapping,
    Coefficients,
    Allocation,
}

#[derive(Default)]
struct PackedPass3d {
    // Storage bindings require nonzero size even for an empty pass.
    mapping: Vec<u32>,
    planes: Vec<[f32; 4]>,
}

pub(super) struct GpuFootprintPack3d {
    passes: [PackedPass3d; 4],
    count: usize,
    bytes: u64,
    work: u64,
    source: blake3::Hash,
}

fn add(a: u64, b: u64) -> Result<u64, PackError3d> {
    a.checked_add(b).ok_or(PackError3d::Arithmetic)
}
fn mul(a: u64, b: u64) -> Result<u64, PackError3d> {
    a.checked_mul(b).ok_or(PackError3d::Arithmetic)
}

impl GpuFootprintPack3d {
    // Buffer limits apply to each separately bound array; host capacity is charged in aggregate.
    pub(super) fn build(
        source: &FootprintPreparedScene3d,
        max_binding_bytes: u64,
        max_host_bytes: u64,
        max_work: u64,
    ) -> Result<Self, PackError3d> {
        let passes = source.uv().scene().camera_passes();
        if !matches!(passes.len(), 1 | 4) {
            return Err(PackError3d::Mapping);
        }
        let mut nominal = size_of::<Self>() as u64;
        let mut work = 64_u64;
        // Bound all allocations and scanning before reserving memory or converting coefficients.
        for (i, pass) in passes.iter().enumerate() {
            let map = source.mapping(i).ok_or(PackError3d::Mapping)?;
            let planes = source.planes(i).ok_or(PackError3d::Mapping)?;
            if pass.vertices().len() % 3 != 0 || map.len() != pass.vertices().len() / 3 {
                return Err(PackError3d::Mapping);
            }
            let map_bytes = mul(map.len().max(1) as u64, 4)?;
            let plane_bytes = mul(planes.len().max(1) as u64, 48)?;
            if map_bytes > max_binding_bytes || plane_bytes > max_binding_bytes {
                return Err(PackError3d::Budget);
            }
            nominal = add(nominal, add(map_bytes, plane_bytes)?)?;
            work = add(
                work,
                add(mul(map.len() as u64, 4)?, mul(planes.len() as u64, 24)?)?,
            )?;
        }
        let limit = max_host_bytes.min(MAX_HOST_BYTES);
        if nominal > limit || work > max_work.min(MAX_WORK) {
            return Err(PackError3d::Budget);
        }
        let mut packed = Self {
            passes: std::array::from_fn(|_| PackedPass3d::default()),
            count: passes.len(),
            bytes: size_of::<Self>() as u64,
            work,
            source: source.digest(),
        };
        for (i, pass) in passes.iter().enumerate() {
            let mapping = source.mapping(i).ok_or(PackError3d::Mapping)?;
            let planes = source.planes(i).ok_or(PackError3d::Mapping)?;
            let draw_bindings = source.uv().draw_bindings(i).ok_or(PackError3d::Mapping)?;
            if draw_bindings.len() != pass.draws().len() {
                return Err(PackError3d::Mapping);
            }
            let dst = &mut packed.passes[i];
            let map_count = mapping.len().max(1);
            let plane_count = planes
                .len()
                .max(1)
                .checked_mul(3)
                .ok_or(PackError3d::Arithmetic)?;
            // Check remaining nominal headroom before each allocation and actual capacity afterward.
            if add(packed.bytes, mul(map_count as u64, 4)?)? > limit {
                return Err(PackError3d::Budget);
            }
            dst.mapping
                .try_reserve_exact(map_count)
                .map_err(|_| PackError3d::Allocation)?;
            packed.bytes = add(packed.bytes, mul(dst.mapping.capacity() as u64, 4)?)?;
            if add(packed.bytes, mul(plane_count as u64, 16)?)? > limit {
                return Err(PackError3d::Budget);
            }
            dst.planes
                .try_reserve_exact(plane_count)
                .map_err(|_| PackError3d::Allocation)?;
            packed.bytes = add(packed.bytes, mul(dst.planes.capacity() as u64, 16)?)?;
            if packed.bytes > limit {
                return Err(PackError3d::Budget);
            }
            for (&index, _vertex) in mapping.iter().zip(pass.vertices().chunks_exact(3)) {
                if index.is_some_and(|v| v as usize >= planes.len() || v == NO_PLANE) {
                    return Err(PackError3d::Mapping);
                }
                dst.mapping.push(index.unwrap_or(NO_PLANE));
            }
            if dst.mapping.is_empty() {
                dst.mapping.push(NO_PLANE);
            }
            for (draw, binding) in pass.draws().iter().zip(draw_bindings) {
                if draw.first_vertex % 3 != 0 || draw.vertex_count % 3 != 0 {
                    return Err(PackError3d::Mapping);
                }
                let start = draw.first_vertex as usize / 3;
                let end = start
                    .checked_add(draw.vertex_count as usize / 3)
                    .ok_or(PackError3d::Arithmetic)?;
                let slice = mapping.get(start..end).ok_or(PackError3d::Mapping)?;
                if slice
                    .iter()
                    .any(|entry| entry.is_some() != binding.is_some())
                {
                    return Err(PackError3d::Mapping);
                }
            }
            for plane in planes {
                for row in plane
                    .gpu_coefficients()
                    .map_err(|_| PackError3d::Coefficients)?
                {
                    dst.planes.push([row[0], row[1], row[2], 0.]);
                }
            }
            if dst.planes.is_empty() {
                dst.planes.extend_from_slice(&[[0.0; 4]; 3]);
            }
        }
        // Failed or rejected admissions do not increment the successful-build counter.
        #[cfg(test)]
        TEST_FOOTPRINT_PACK_BUILDS.with(|count| count.set(count.get().saturating_add(1)));
        Ok(packed)
    }
    pub(super) fn pass(&self, index: usize) -> Option<(&[u32], &[[f32; 4]])> {
        if index >= self.count {
            return None;
        }
        Some((&self.passes[index].mapping, &self.passes[index].planes))
    }
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }
    pub(super) fn work(&self) -> u64 {
        self.work
    }
    pub(super) fn source(&self) -> blake3::Hash {
        self.source
    }
}

#[cfg(test)]
#[path = "gpu_footprint_pack_tests.rs"]
mod tests;
