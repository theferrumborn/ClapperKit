//! Bounded shared CPU mip chains for one immutable prepared texture snapshot.
// The caller retains and separately charges the borrowed decoded base pixels.
use super::{
    mipmap::{MipChain3d, MipError3d},
    texture::BoundOpaqueTexture3d,
};
use std::mem::size_of;

const MAX_BINDINGS: usize = 4 * rve_scene::texture3d::MAX_TEXTURE_BINDINGS_3D;
const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_WORK: u64 = 1_000_000_000;
// The temporary fixed reference table is stack-resident during each borrow.
const STACK_ALLOWANCE: u64 = (2 * MAX_BINDINGS * size_of::<usize>()) as u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MipSetError3d {
    Budget,
    Arithmetic,
    Allocation,
    Chain(MipError3d),
}
fn add(a: u64, b: u64) -> Result<u64, MipSetError3d> {
    a.checked_add(b).ok_or(MipSetError3d::Arithmetic)
}
fn mul(a: u64, b: u64) -> Result<u64, MipSetError3d> {
    a.checked_mul(b).ok_or(MipSetError3d::Arithmetic)
}

pub(super) struct MipChainSet3d<'a> {
    chains: Vec<MipChain3d<'a>>,
    binding_map: Vec<usize>,
    retained: u64,
    peak: u64,
    build_work: u64,
    view_work: u64,
}
// Nominal storage is a lower bound; build still checks actual vector capacities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MipSetPreflight3d {
    pub nominal_peak_bytes: u64,
    pub preflight_work: u64,
    pub build_work: u64,
    pub view_work: u64,
    pub unique_count: usize,
}
impl<'a> MipChainSet3d<'a> {
    // Admission covers this scan, a subsequent build, and one borrowed view.
    // Pixel values and actual allocator capacities remain build-time checks.
    pub(super) fn preflight(
        textures: &[BoundOpaqueTexture3d],
        max_bytes: u64,
        max_work: u64,
    ) -> Result<MipSetPreflight3d, MipSetError3d> {
        let n = textures.len();
        if n > MAX_BINDINGS {
            return Err(MipSetError3d::Budget);
        }
        let limit = max_work.min(MAX_WORK);
        let scan = add(
            add(512, mul(n as u64, 512)?)?,
            mul(mul(n as u64, n as u64)?, 256)?,
        )?;
        let preflight_work = add(scan, mul(n as u64, 256)?)?;
        let view_work = add(512, mul(n as u64, 8)?)?;
        if preflight_work > limit {
            return Err(MipSetError3d::Budget);
        }
        let mut peak = add(
            add(size_of::<Self>() as u64, STACK_ALLOWANCE)?,
            add(
                mul(n as u64, size_of::<MipChain3d<'a>>() as u64)?,
                mul(n as u64, size_of::<usize>() as u64)?,
            )?,
        )?;
        let mut first = [0usize; MAX_BINDINGS];
        let mut unique_count = 0usize;
        let mut build_work = scan;
        for (index, texture) in textures.iter().enumerate() {
            if texture.asset_id().is_empty() || texture.asset_id().len() > 128 {
                return Err(MipSetError3d::Budget);
            }
            let duplicate = (0..unique_count).any(|j| {
                let prior = &textures[first[j]];
                prior.asset_id() == texture.asset_id()
                    && prior.source_hash() == texture.source_hash()
                    && prior.texture().size() == texture.texture().size()
                    && std::ptr::eq(
                        prior.texture().linear_rgba(),
                        texture.texture().linear_rgba(),
                    )
            });
            if !duplicate {
                let [w, h] = texture.texture().size();
                let plan = MipChain3d::preflight(
                    w,
                    h,
                    texture.texture().linear_rgba().len(),
                    u64::MAX,
                    u64::MAX,
                )
                .map_err(MipSetError3d::Chain)?;
                peak = add(peak, plan.nominal_bytes)?;
                build_work = add(build_work, plan.work)?;
                first[unique_count] = index;
                unique_count += 1;
            }
        }
        if peak > max_bytes.min(MAX_BYTES)
            || add(preflight_work, add(build_work, view_work)?)? > limit
        {
            return Err(MipSetError3d::Budget);
        }
        Ok(MipSetPreflight3d {
            nominal_peak_bytes: peak,
            preflight_work,
            build_work,
            view_work,
            unique_count,
        })
    }
    pub(super) fn build(
        textures: &'a [BoundOpaqueTexture3d],
        max_bytes: u64,
        max_work: u64,
    ) -> Result<Self, MipSetError3d> {
        let n = textures.len();
        if n > MAX_BINDINGS {
            return Err(MipSetError3d::Budget);
        }
        let bytes_limit = max_bytes.min(MAX_BYTES);
        let work_limit = max_work.min(MAX_WORK);
        // Charge the full quadratic owner/ID scan and a single temporary view.
        let scan = add(
            add(512, mul(n as u64, 512)?)?,
            mul(mul(n as u64, n as u64)?, 256)?,
        )?;
        let view_work = add(512, mul(n as u64, 8)?)?;
        if add(scan, view_work)? > work_limit {
            return Err(MipSetError3d::Budget);
        }
        let base = add(size_of::<Self>() as u64, STACK_ALLOWANCE)?;
        let nominal_mips = mul(n as u64, size_of::<MipChain3d<'a>>() as u64)?;
        let nominal_map = mul(n as u64, size_of::<usize>() as u64)?;
        if add(base, add(nominal_mips, nominal_map)?)? > bytes_limit {
            return Err(MipSetError3d::Budget);
        }
        let mut chains = Vec::new();
        chains
            .try_reserve_exact(n)
            .map_err(|_| MipSetError3d::Allocation)?;
        let mut peak = add(
            base,
            mul(chains.capacity() as u64, size_of::<MipChain3d<'a>>() as u64)?,
        )?;
        // Recheck actual capacity before allocating the binding map.
        if add(peak, nominal_map)? > bytes_limit {
            return Err(MipSetError3d::Budget);
        }
        let mut binding_map = Vec::new();
        binding_map
            .try_reserve_exact(n)
            .map_err(|_| MipSetError3d::Allocation)?;
        peak = add(
            peak,
            mul(binding_map.capacity() as u64, size_of::<usize>() as u64)?,
        )?;
        if peak > bytes_limit {
            return Err(MipSetError3d::Budget);
        }
        let mut first = [0usize; MAX_BINDINGS];
        let mut build_work = scan;
        for (index, texture) in textures.iter().enumerate() {
            if texture.asset_id().is_empty() || texture.asset_id().len() > 128 {
                return Err(MipSetError3d::Budget);
            }
            let duplicate = (0..chains.len()).find(|&j| {
                let prior = &textures[first[j]];
                prior.asset_id() == texture.asset_id()
                    && prior.source_hash() == texture.source_hash()
                    && prior.texture().size() == texture.texture().size()
                    && std::ptr::eq(
                        prior.texture().linear_rgba(),
                        texture.texture().linear_rgba(),
                    )
            });
            let slot = if let Some(slot) = duplicate {
                slot
            } else {
                let [w, h] = texture.texture().size();
                let remaining_bytes = bytes_limit.checked_sub(peak).ok_or(MipSetError3d::Budget)?;
                let remaining_work = work_limit
                    .checked_sub(add(build_work, view_work)?)
                    .ok_or(MipSetError3d::Budget)?;
                let chain = MipChain3d::build(
                    w,
                    h,
                    texture.texture().linear_rgba(),
                    remaining_bytes,
                    remaining_work,
                )
                .map_err(MipSetError3d::Chain)?;
                peak = add(peak, chain.owned_bytes())?;
                build_work = add(build_work, chain.model_work())?;
                if peak > bytes_limit || add(build_work, view_work)? > work_limit {
                    return Err(MipSetError3d::Budget);
                }
                let slot = chains.len();
                first[slot] = index;
                chains.push(chain);
                slot
            };
            binding_map.push(slot);
        }
        Ok(Self {
            chains,
            binding_map,
            retained: peak - STACK_ALLOWANCE,
            peak,
            build_work,
            view_work,
        })
    }
    // A fixed stack table avoids a self-referential Vec or another heap allocation.
    pub(super) fn with_chains<R>(
        &self,
        max_work: u64,
        f: impl FnOnce(&[&MipChain3d<'a>]) -> R,
    ) -> Result<R, MipSetError3d> {
        if self.view_work > max_work.min(MAX_WORK) {
            return Err(MipSetError3d::Budget);
        }
        if self.binding_map.is_empty() {
            return Ok(f(&[]));
        }
        let mut views = [&self.chains[0]; MAX_BINDINGS];
        for (dest, &index) in views.iter_mut().zip(&self.binding_map) {
            *dest = &self.chains[index];
        }
        Ok(f(&views[..self.binding_map.len()]))
    }
    pub(super) fn unique_count(&self) -> usize {
        self.chains.len()
    }
    pub(super) fn retained_bytes(&self) -> u64 {
        self.retained
    }
    pub(super) fn peak_bytes(&self) -> u64 {
        self.peak
    }
    pub(super) fn build_work(&self) -> u64 {
        self.build_work
    }
    pub(super) fn view_work(&self) -> u64 {
        self.view_work
    }
}

#[cfg(test)]
#[path = "mip_set_tests.rs"]
mod tests;
