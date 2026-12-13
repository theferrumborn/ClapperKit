//! Raster-independent, bounded control-point plans for Scene11 held drawings.

use crate::RenderError;
use rve_scene::vector::{PathCommand, VectorPath};
use rve_scene::{FrameRate, FrameSample, LineBoil};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoilRole {
    Source,
    Mask,
}

#[derive(Clone, Copy)]
pub(super) struct BoilContext<'a> {
    pub modifier: &'a LineBoil,
    pub fps: FrameRate,
    pub scene_seed: u64,
    pub visual_seed: u64,
    pub role: BoilRole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BoilState {
    // Keep all 128 bits internal; JSON integer implementations need not support this range.
    pub phase: u128,
    pub amplitude: [u64; 2],
    pub bindings: [u8; 32],
}

pub(super) struct BoilPlan {
    assignments: Vec<usize>,
    domains: Vec<[u8; 32]>,
    bindings: [u8; 32],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PlanReservation {
    pub retained: usize,
    pub transient: usize,
}

fn overflow() -> RenderError {
    RenderError::ResourceLimit("vector boil storage arithmetic")
}

fn product(count: usize, bytes: usize) -> Result<usize, RenderError> {
    count.checked_mul(bytes).ok_or_else(overflow)
}

pub(super) fn plan_reservation(slots: usize) -> Result<PlanReservation, RenderError> {
    let retained = std::mem::size_of::<BoilPlan>()
        .checked_add(2 * std::mem::size_of::<usize>())
        .and_then(|n| n.checked_add(product(slots, std::mem::size_of::<usize>() + 32).ok()?))
        .ok_or_else(overflow)?;
    // Borrowed ID sorting, alias-validation BTreeMap growth and one offset per unique ID.
    // The 160-byte map allowance is conservative for the standard library's borrowed-key nodes.
    let transient = product(
        slots,
        std::mem::size_of::<(&str, usize)>() + 160 + std::mem::size_of::<[f64; 2]>(),
    )?;
    Ok(PlanReservation {
        retained,
        transient,
    })
}

fn text(hash: &mut blake3::Hasher, value: &str) {
    hash.update(&(value.len() as u64).to_le_bytes());
    hash.update(value.as_bytes());
}

fn domain_hasher(context: BoilContext<'_>, key: &str) -> blake3::Hasher {
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-vector-boil-point-v1");
    hash.update(&context.scene_seed.to_le_bytes());
    hash.update(&context.visual_seed.to_le_bytes());
    hash.update(&context.modifier.seed.to_le_bytes());
    hash.update(&[match context.role {
        BoilRole::Source => 0,
        BoilRole::Mask => 1,
    }]);
    text(&mut hash, key);
    text(&mut hash, &context.modifier.path_id);
    hash
}

pub(super) fn admission_signature(context: BoilContext<'_>, key: &str) -> blake3::Hash {
    let mut hash = domain_hasher(context, key);
    hash.update(b"admission");
    for value in context.modifier.amplitude {
        hash.update(&value.to_bits().to_le_bytes());
    }
    hash.update(&context.modifier.drawing_rate_hz.numerator.to_le_bytes());
    hash.update(&context.modifier.drawing_rate_hz.denominator.to_le_bytes());
    hash.update(&(context.modifier.point_ids.len() as u64).to_le_bytes());
    for id in &context.modifier.point_ids {
        text(&mut hash, id);
    }
    hash.finalize()
}

pub(super) fn domain_signature(context: BoilContext<'_>, key: &str) -> blake3::Hash {
    let mut hash = domain_hasher(context, key);
    hash.update(b"ordered-bindings");
    for id in &context.modifier.point_ids {
        text(&mut hash, id);
    }
    hash.finalize()
}

impl BoilPlan {
    /// Caller reserves storage and validates resolved bindings before entering this allocator.
    pub fn compile(context: BoilContext<'_>, key: &str) -> Self {
        let ids = &context.modifier.point_ids;
        let mut ordered = Vec::with_capacity(ids.len());
        ordered.extend(ids.iter().enumerate().map(|(slot, id)| (id.as_str(), slot)));
        // Unstable sorting is in-place; semantic IDs, never this ordering, seed the offsets.
        ordered.sort_unstable_by(|a, b| a.0.cmp(b.0));
        let mut assignments = vec![0; ids.len()];
        let mut domains = Vec::with_capacity(ids.len());
        let base = domain_hasher(context, key);
        let mut previous = None;
        let mut index = 0;
        for (id, slot) in ordered {
            if previous != Some(id) {
                let mut hash = base.clone();
                text(&mut hash, id);
                domains.push(*hash.finalize().as_bytes());
                index = domains.len() - 1;
                previous = Some(id);
            }
            assignments[slot] = index;
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-vector-boil-ordered-domains-v1");
        for index in &assignments {
            hash.update(&domains[*index]);
        }
        Self {
            assignments,
            domains,
            bindings: *hash.finalize().as_bytes(),
        }
    }

    pub fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<usize>()
            + self.assignments.capacity() * std::mem::size_of::<usize>()
            + self.domains.capacity() * std::mem::size_of::<[u8; 32]>()
    }

    pub fn slots(&self) -> usize {
        self.assignments.len()
    }

    pub fn state(
        &self,
        context: BoilContext<'_>,
        sample: FrameSample,
    ) -> Result<BoilState, RenderError> {
        let phase = context
            .fps
            .sample_ticks_floor_rational(sample, context.modifier.drawing_rate_hz)
            .map_err(super::vector::error)?;
        Ok(BoilState {
            phase,
            amplitude: context.modifier.amplitude.map(f64::to_bits),
            bindings: self.bindings,
        })
    }

    pub fn apply(
        &self,
        path: &mut VectorPath,
        state: BoilState,
        coordinate_limit: f64,
    ) -> Result<(), RenderError> {
        let amplitude = state.amplitude.map(f64::from_bits);
        if amplitude.iter().all(|value| *value == 0.0) {
            return Ok(());
        }
        let mut offsets = Vec::with_capacity(self.domains.len());
        for domain in &self.domains {
            let mut hash = blake3::Hasher::new();
            hash.update(b"rve-vector-boil-drawing-v1");
            hash.update(domain);
            hash.update(&state.phase.to_le_bytes());
            let digest = hash.finalize();
            let mut offset = [0.0; 2];
            for axis in 0..2 {
                if amplitude[axis] != 0.0 {
                    let word = u64::from_le_bytes(
                        digest.as_bytes()[axis * 8..axis * 8 + 8]
                            .try_into()
                            .expect("fixed eight-byte word"),
                    );
                    // The upper 53 bits map exactly to [0,1), then to [-1,1).
                    let unit = (word >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0);
                    offset[axis] = (unit * 2.0 - 1.0) * amplitude[axis];
                }
            }
            offsets.push(offset);
        }
        let mut slot = 0;
        let mut move_point = |point: &mut [f64; 2]| -> Result<(), RenderError> {
            let index = *self
                .assignments
                .get(slot)
                .ok_or_else(|| super::vector::error("boil control-slot correspondence changed"))?;
            for axis in 0..2 {
                // Zero axes preserve original signed zero and all other coordinate bits verbatim.
                if amplitude[axis] != 0.0 {
                    point[axis] += offsets[index][axis];
                }
                if !point[axis].is_finite() || point[axis].abs() > coordinate_limit {
                    return Err(super::vector::error(
                        "boiled coordinates exceed coordinate budget",
                    ));
                }
            }
            slot += 1;
            Ok(())
        };
        for command in &mut path.commands {
            match command {
                PathCommand::Move { to } | PathCommand::Line { to } => move_point(to)?,
                PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                } => {
                    move_point(control1)?;
                    move_point(control2)?;
                    move_point(to)?;
                }
                PathCommand::Close {} => {}
            }
        }
        if slot != self.assignments.len() {
            return Err(super::vector::error(
                "boil control-slot correspondence changed",
            ));
        }
        Ok(())
    }
}
