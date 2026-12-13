use crate::AnimationError;
use rve_core::FrameSample;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Analytical particles use frame units: velocity is units/frame and acceleration units/frame².
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParticleEmitter {
    /// Seed for deterministic particle birth parameters.
    pub seed: u64,
    /// First frame on which particles are emitted.
    pub start_frame: u64,
    /// Number of frames between emission bursts.
    pub interval_frames: u64,
    /// Number of particles emitted in each burst.
    pub burst_count: u32,
    /// Lifetime of each particle in frames.
    pub lifetime_frames: u64,
    /// None emits indefinitely; no maximum composition duration is imposed.
    pub emissions: Option<u64>,
    /// Particle birth position in content-local coordinates.
    pub origin: [f64; 2],
    /// Each axis is a symmetric uniform offset around origin, sampled once at birth.
    pub position_spread: [f64; 2],
    /// Per-axis minimum birth velocity in units per frame.
    pub velocity_min: [f64; 2],
    /// Per-axis maximum birth velocity in units per frame.
    pub velocity_max: [f64; 2],
    /// Constant per-axis acceleration in local units per frame squared.
    pub acceleration: [f64; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParticleLimits {
    pub max_active_particles: usize,
}

impl Default for ParticleLimits {
    fn default() -> Self {
        Self {
            max_active_particles: 100_000,
        }
    }
}

/// A tuple identity avoids overflowing an emission*burst ordinal on very long timelines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ParticleId {
    pub emission: u64,
    pub index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particle {
    pub id: ParticleId,
    pub birth_frame: u64,
    pub age_frames: u64,
    pub progress: f64,
    pub position: [f64; 2],
    pub velocity: [f64; 2],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampledParticle {
    pub id: ParticleId,
    pub birth_frame: u64,
    /// The integer floor is retained for callers reporting old age labels, never for trajectory math.
    pub age_frames: u64,
    pub age_sample: FrameSample,
    pub progress: f64,
    pub position: [f64; 2],
    pub velocity: [f64; 2],
}
impl From<Particle> for SampledParticle {
    fn from(particle: Particle) -> Self {
        Self {
            id: particle.id,
            birth_frame: particle.birth_frame,
            age_frames: particle.age_frames,
            age_sample: FrameSample::integer(particle.age_frames),
            progress: particle.progress,
            position: particle.position,
            velocity: particle.velocity,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompiledEmitter {
    emitter: ParticleEmitter,
    max_active_particles: usize,
}

impl ParticleEmitter {
    pub fn compile(&self, limits: &ParticleLimits) -> Result<CompiledEmitter, AnimationError> {
        if self.interval_frames == 0
            || self.burst_count == 0
            || self.lifetime_frames == 0
            || self.emissions == Some(0)
        {
            return Err(AnimationError::Invalid(
                "particle interval, burst, lifetime and finite emission count must be positive"
                    .into(),
            ));
        }
        for vector in [
            self.origin,
            self.position_spread,
            self.velocity_min,
            self.velocity_max,
            self.acceleration,
        ] {
            if !vector.iter().all(|value| value.is_finite()) {
                return Err(AnimationError::Invalid(
                    "particle coordinates and velocities must be finite".into(),
                ));
            }
        }
        for axis in 0..2 {
            if self.position_spread[axis] < 0.0 || self.velocity_min[axis] > self.velocity_max[axis]
            {
                return Err(AnimationError::Invalid(
                    "particle spread must be nonnegative and velocity ranges ordered".into(),
                ));
            }
        }
        // Include only emission events reachable by the u64 frame clock, without multiplying duration.
        let reachable =
            (u128::from(u64::MAX - self.start_frame) / u128::from(self.interval_frames)) + 1;
        let overlapping =
            u128::from(self.lifetime_frames - 1) / u128::from(self.interval_frames) + 1;
        let active_events = overlapping
            .min(reachable)
            .min(self.emissions.map_or(u128::MAX, u128::from));
        let maximum = active_events * u128::from(self.burst_count);
        if maximum > limits.max_active_particles as u128 {
            return Err(AnimationError::WorkLimit {
                resource: "active particles",
                requested: maximum,
                limit: limits.max_active_particles as u128,
            });
        }
        Ok(CompiledEmitter {
            emitter: self.clone(),
            max_active_particles: limits.max_active_particles,
        })
    }
}

impl CompiledEmitter {
    pub fn particles_at_sample(
        &self,
        sample: FrameSample,
    ) -> Result<Vec<SampledParticle>, AnimationError> {
        let mut output = Vec::new();
        self.evaluate_into_sample(sample, &mut output)?;
        Ok(output)
    }

    pub fn evaluate_into_sample(
        &self,
        sample: FrameSample,
        output: &mut Vec<SampledParticle>,
    ) -> Result<(), AnimationError> {
        output.clear();
        let result = self.fill_sample(sample, output);
        if result.is_err() {
            output.clear();
        }
        result
    }

    fn fill_sample(
        &self,
        sample: FrameSample,
        output: &mut Vec<SampledParticle>,
    ) -> Result<(), AnimationError> {
        let emitter = &self.emitter;
        let Ok(elapsed) = sample.checked_sub_integer(emitter.start_frame) else {
            return Ok(());
        };
        let mut latest = elapsed.whole() / emitter.interval_frames;
        if let Some(count) = emitter.emissions {
            latest = latest.min(count - 1);
        }
        // Birth/death knots are integral; floor is sufficient only for selecting live event IDs.
        let oldest_age = elapsed.whole().saturating_sub(emitter.lifetime_frames - 1);
        let first = oldest_age.div_ceil(emitter.interval_frames);
        if first > latest {
            return Ok(());
        }
        let count = (u128::from(latest) - u128::from(first) + 1) * u128::from(emitter.burst_count);
        if count > self.max_active_particles as u128 {
            return Err(AnimationError::WorkLimit {
                resource: "active particles",
                requested: count,
                limit: self.max_active_particles as u128,
            });
        }
        output
            .try_reserve(count as usize)
            .map_err(|_| AnimationError::Invalid("cannot allocate evaluated particles".into()))?;
        for emission in first..=latest {
            let birth_frame = emission
                .checked_mul(emitter.interval_frames)
                .and_then(|offset| emitter.start_frame.checked_add(offset))
                .ok_or(AnimationError::Overflow(
                    "computing sampled particle birth frame",
                ))?;
            let age_sample = sample
                .checked_sub_integer(birth_frame)
                .map_err(|_| AnimationError::Overflow("computing sampled particle age"))?;
            let t = age_sample.relative_as_f64();
            for index in 0..emitter.burst_count {
                let id = ParticleId { emission, index };
                let mut position = [0.0; 2];
                let mut velocity = [0.0; 2];
                for axis in 0..2 {
                    let jitter = (random_unit(emitter.seed, id, axis as u64) * 2.0 - 1.0)
                        * emitter.position_spread[axis];
                    let random = random_unit(emitter.seed, id, axis as u64 + 2);
                    let initial_velocity = sampled_velocity(
                        emitter.velocity_min[axis],
                        emitter.velocity_max[axis],
                        random,
                    );
                    velocity[axis] = initial_velocity + emitter.acceleration[axis] * t;
                    position[axis] = emitter.origin[axis]
                        + jitter
                        + initial_velocity * t
                        + acceleration_displacement(emitter.acceleration[axis], t);
                }
                if !position
                    .iter()
                    .chain(&velocity)
                    .all(|value| value.is_finite())
                {
                    return Err(AnimationError::Numerical(
                        "evaluating sampled analytical particle trajectory",
                    ));
                }
                output.push(SampledParticle {
                    id,
                    birth_frame,
                    age_frames: age_sample.whole(),
                    age_sample,
                    progress: if emitter.lifetime_frames == 1 {
                        0.0
                    } else if sample.is_integral() {
                        // Keep legacy integer trajectory/style bits; fractional samples use exact bracketing.
                        age_sample.whole() as f64 / (emitter.lifetime_frames - 1) as f64
                    } else {
                        age_sample.ratio_between(0, emitter.lifetime_frames - 1)
                    },
                    position,
                    velocity,
                });
            }
        }
        Ok(())
    }

    pub fn particles_at(&self, frame: u64) -> Result<Vec<Particle>, AnimationError> {
        let mut output = Vec::new();
        self.evaluate_into(frame, &mut output)?;
        Ok(output)
    }

    /// Reuses caller allocation; errors clear partial output so it cannot be mistaken for a frame.
    pub fn evaluate_into(
        &self,
        frame: u64,
        output: &mut Vec<Particle>,
    ) -> Result<(), AnimationError> {
        output.clear();
        let result = self.fill(frame, output);
        if result.is_err() {
            output.clear();
        }
        result
    }

    fn fill(&self, frame: u64, output: &mut Vec<Particle>) -> Result<(), AnimationError> {
        let emitter = &self.emitter;
        let Some(elapsed) = frame.checked_sub(emitter.start_frame) else {
            return Ok(());
        };
        let mut latest = elapsed / emitter.interval_frames;
        if let Some(count) = emitter.emissions {
            latest = latest.min(count - 1);
        }
        // Death is exclusive: age == lifetime is absent, including at an emission boundary.
        let oldest_age = elapsed.saturating_sub(emitter.lifetime_frames - 1);
        let first = oldest_age.div_ceil(emitter.interval_frames);
        if first > latest {
            return Ok(());
        }
        let count = (u128::from(latest) - u128::from(first) + 1) * u128::from(emitter.burst_count);
        if count > self.max_active_particles as u128 {
            return Err(AnimationError::WorkLimit {
                resource: "active particles",
                requested: count,
                limit: self.max_active_particles as u128,
            });
        }
        output
            .try_reserve(count as usize)
            .map_err(|_| AnimationError::Invalid("cannot allocate evaluated particles".into()))?;
        // Work is proportional to particles alive now, never to elapsed frames or dead particles.
        for emission in first..=latest {
            let birth_frame = emission
                .checked_mul(emitter.interval_frames)
                .and_then(|offset| emitter.start_frame.checked_add(offset))
                .ok_or(AnimationError::Overflow("computing particle birth frame"))?;
            let age_frames = frame - birth_frame;
            let t = age_frames as f64;
            for index in 0..emitter.burst_count {
                let id = ParticleId { emission, index };
                let mut position = [0.0; 2];
                let mut velocity = [0.0; 2];
                for axis in 0..2 {
                    let jitter = (random_unit(emitter.seed, id, axis as u64) * 2.0 - 1.0)
                        * emitter.position_spread[axis];
                    let random = random_unit(emitter.seed, id, axis as u64 + 2);
                    let initial_velocity = sampled_velocity(
                        emitter.velocity_min[axis],
                        emitter.velocity_max[axis],
                        random,
                    );
                    velocity[axis] = initial_velocity + emitter.acceleration[axis] * t;
                    position[axis] = emitter.origin[axis]
                        + jitter
                        + initial_velocity * t
                        + acceleration_displacement(emitter.acceleration[axis], t);
                }
                if !position
                    .iter()
                    .chain(&velocity)
                    .all(|value| value.is_finite())
                {
                    return Err(AnimationError::Numerical(
                        "evaluating analytical particle trajectory",
                    ));
                }
                output.push(Particle {
                    id,
                    birth_frame,
                    age_frames,
                    progress: if emitter.lifetime_frames == 1 {
                        0.0
                    } else {
                        age_frames as f64 / (emitter.lifetime_frames - 1) as f64
                    },
                    position,
                    velocity,
                });
            }
        }
        Ok(())
    }
}

fn sampled_velocity(minimum: f64, maximum: f64, random: f64) -> f64 {
    // A zero-width authored velocity range is independent of the random seed.
    // Preserve its bits before weighted terms can underflow or round separately.
    if minimum.to_bits() == maximum.to_bits() {
        minimum
    } else {
        // Weighted interpolation avoids overflowing max-min for wide signed ranges.
        minimum * (1.0 - random) + maximum * random
    }
}

fn acceleration_displacement(acceleration: f64, age: f64) -> f64 {
    if acceleration != 0.0 && acceleration.abs() < 2.0 * f64::MIN_POSITIVE {
        // Halving a tiny acceleration can lose bits before a long age magnifies
        // them. Exact power-of-two scaling first normalizes that coefficient. For
        // the supported age <= 2^64, this branch cannot overflow its intermediates.
        const SCALE: f64 = 18_014_398_509_481_984.0; // 2^54
        const INVERSE: f64 = 1.0 / SCALE;
        ((0.5 * (acceleration * SCALE) * age) * age) * INVERSE
    } else {
        // Keep the established expression order and bits for ordinary accelerations.
        (0.5 * acceleration * age) * age
    }
}

fn random_unit(seed: u64, id: ParticleId, channel: u64) -> f64 {
    // Counter-based SplitMix64 hashing has no mutable RNG stream or dependence on seek order.
    let value = mix(seed
        ^ mix(id.emission)
        ^ mix(u64::from(id.index).wrapping_add(0x9e37_79b9_7f4a_7c15))
        ^ mix(channel.wrapping_add(0xd1b5_4a32_d192_ed03)));
    (value >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
}

fn mix(mut value: u64) -> u64 {
    // Wrapping is deliberate unsigned hash arithmetic, never timeline arithmetic.
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlaybackDirection, TimelineMapping};
    use proptest::prelude::*;

    fn emitter() -> ParticleEmitter {
        ParticleEmitter {
            seed: 42,
            start_frame: 0,
            interval_frames: 2,
            burst_count: 2,
            lifetime_frames: 5,
            emissions: None,
            origin: [3.0, 4.0],
            position_spread: [0.0, 0.0],
            velocity_min: [1.0, -2.0],
            velocity_max: [1.0, -2.0],
            acceleration: [0.0, 1.0],
        }
    }

    #[test]
    fn constant_velocity_ranges_do_not_depend_on_random_weights() {
        for value in [f64::from_bits(1), 0.1] {
            for seed in 0..32 {
                let mut source = emitter();
                source.seed = seed;
                source.origin = [0.0; 2];
                source.position_spread = [0.0; 2];
                source.acceleration = [0.0; 2];
                source.velocity_min = [value, -value];
                source.velocity_max = source.velocity_min;
                source.emissions = Some(1);
                let compiled = source.compile(&ParticleLimits::default()).unwrap();
                for particle in compiled.particles_at(1).unwrap() {
                    assert_eq!(particle.velocity, [value, -value]);
                    assert_eq!(particle.position, [value, -value]);
                }
                for particle in compiled
                    .particles_at_sample(FrameSample::new(1, 1, 2).unwrap())
                    .unwrap()
                {
                    assert_eq!(particle.velocity, [value, -value]);
                    assert_eq!(particle.position, [value * 1.5, -value * 1.5]);
                }
            }
        }
        // The old weighted expression can erase a nonzero constant velocity.
        let tiny = f64::from_bits(1);
        assert_eq!(tiny * 0.5 + tiny * 0.5, 0.0);
    }

    #[test]
    fn subnormal_acceleration_keeps_representable_long_age_displacement() {
        let mut source = emitter();
        source.origin = [0.0; 2];
        source.position_spread = [0.0; 2];
        source.velocity_min = [0.0; 2];
        source.velocity_max = [0.0; 2];
        source.burst_count = 1;
        source.emissions = Some(1);
        source.lifetime_frames = u64::MAX;
        let minimum = f64::from_bits(1);
        source.acceleration = [minimum, -minimum];
        let compiled = source.compile(&ParticleLimits::default()).unwrap();
        for (age, exponent) in [
            (1_u64 << 40, -995_i32),
            (1_u64 << 63, -949_i32),
            (u64::MAX - 1, -947_i32),
        ] {
            // Power-of-two ages give 2^(2k-1075) exactly; the near-u64::MAX
            // result rounds to the same value as age 2^64 at f64 precision.
            let expected = f64::from_bits(((exponent + 1023) as u64) << 52);
            let particle = compiled.particles_at(age).unwrap()[0];
            assert_eq!(particle.position, [expected, -expected]);
            assert_eq!(
                particle.velocity,
                [minimum * age as f64, -minimum * age as f64]
            );
            // The former expression is a negative control: halving first loses the acceleration.
            assert_eq!((0.5 * minimum * age as f64) * age as f64, 0.0);
        }
        // (2^40 + 1/2)^2 * 2^-1075 rounds to 2^-995 + 2^-1035.
        let expected = f64::from_bits(28_u64 << 52) + f64::from_bits(1_u64 << 39);
        let sample = FrameSample::new(1_u64 << 40, 1, 2).unwrap();
        let particle = compiled.particles_at_sample(sample).unwrap()[0];
        assert_eq!(particle.position, [expected, -expected]);
        assert_eq!(compiled.particles_at_sample(sample).unwrap()[0], particle);
        // A displacement genuinely below the representable range must still round to zero.
        assert_eq!(
            compiled
                .particles_at_sample(FrameSample::new(0, 1, u32::MAX).unwrap())
                .unwrap()[0]
                .position,
            [0.0; 2]
        );

        // A small age can still have a representable subnormal displacement.
        source.acceleration = [0.5 * f64::MIN_POSITIVE, -0.5 * f64::MIN_POSITIVE];
        let compiled = source.compile(&ParticleLimits::default()).unwrap();
        let expected = f64::from_bits(1_u64 << 48); // 2^-1026 = 2^-1023 * (1/2)^2 / 2
        assert_eq!(
            compiled
                .particles_at_sample(FrameSample::new(0, 1, 2).unwrap())
                .unwrap()[0]
                .position,
            [expected, -expected]
        );

        // The smallest normal bin can also lose an odd low bit when halved.
        source.acceleration = [f64::from_bits(0x0010_0000_0000_0001), 0.0];
        let compiled = source.compile(&ParticleLimits::default()).unwrap();
        let expected = f64::from_bits((80_u64 << 52) | 1); // (2^52+1)*2^-995
        assert_eq!(
            compiled.particles_at(1_u64 << 40).unwrap()[0].position,
            [expected, 0.0]
        );
    }

    #[test]
    fn ordinary_acceleration_keeps_legacy_expression_bits() {
        for acceleration in [
            0.0,
            -0.0,
            2.0 * f64::MIN_POSITIVE,
            -2.0 * f64::MIN_POSITIVE,
            1.0,
            -3.0,
            f64::MAX / 16.0,
        ] {
            for age in [0.0, 0.25, 1.0, 2.0, 1024.0, u64::MAX as f64] {
                // Preserve the public API's legacy result, including genuine overflow.
                let expected = (0.5 * acceleration * age) * age;
                assert_eq!(
                    acceleration_displacement(acceleration, age).to_bits(),
                    expected.to_bits()
                );
            }
        }
    }

    #[test]
    fn fractional_ballistics_continue_to_exclusive_death_with_clamped_style_progress() {
        let compiled = emitter().compile(&ParticleLimits::default()).unwrap();
        let particles = compiled
            .particles_at_sample(FrameSample::new(0, 1, 2).unwrap())
            .unwrap();
        assert_eq!(particles[0].position, [3.5, 3.125]);
        assert_eq!(particles[0].velocity, [1.0, -1.5]);
        assert_eq!(particles[0].age_sample, FrameSample::new(0, 1, 2).unwrap());
        assert_eq!(particles[0].progress, 0.125);
        let particles = compiled
            .particles_at_sample(FrameSample::new(4, 3, 4).unwrap())
            .unwrap();
        assert_eq!(particles[0].position, [7.75, 5.78125]);
        assert_eq!(particles[0].progress, 1.0);
        assert_eq!(particles[0].id.emission, 0);
        assert_eq!(
            compiled
                .particles_at_sample(FrameSample::integer(5))
                .unwrap()[0]
                .id
                .emission,
            1
        );
        let mut single = emitter();
        single.lifetime_frames = 1;
        let particle = single
            .compile(&ParticleLimits::default())
            .unwrap()
            .particles_at_sample(FrameSample::new(0, 3, 4).unwrap())
            .unwrap()[0];
        assert_eq!(particle.progress, 0.0);
        assert_eq!(particle.position[0], 3.75);
    }

    #[test]
    fn sampled_particles_preserve_integral_bits_and_random_access_at_high_onsets() {
        for onset in [0, (1 << 53) + 7, u64::MAX - 8] {
            let mut source = emitter();
            source.start_frame = onset;
            source.position_spread = [3.0, 4.0];
            let compiled = source.compile(&ParticleLimits::default()).unwrap();
            for offset in [0, 4, 1, 7, 2] {
                let expected = compiled
                    .particles_at(onset + offset)
                    .unwrap()
                    .into_iter()
                    .map(Into::into)
                    .collect::<Vec<SampledParticle>>();
                assert_eq!(
                    compiled
                        .particles_at_sample(FrameSample::integer(onset + offset))
                        .unwrap(),
                    expected
                );
            }
            let at = FrameSample::new(onset + 3, 1, 2).unwrap();
            let expected = compiled.particles_at_sample(at).unwrap();
            compiled
                .particles_at_sample(FrameSample::new(onset, 1, 4).unwrap())
                .unwrap();
            assert_eq!(compiled.particles_at_sample(at).unwrap(), expected);
        }
        let mut wide = emitter();
        wide.lifetime_frames = u64::MAX;
        wide.emissions = Some(1);
        let compiled = wide.compile(&ParticleLimits::default()).unwrap();
        let frame = u64::MAX - 2;
        assert_eq!(
            compiled
                .particles_at_sample(FrameSample::integer(frame))
                .unwrap(),
            compiled
                .particles_at(frame)
                .unwrap()
                .into_iter()
                .map(Into::into)
                .collect::<Vec<SampledParticle>>()
        );
    }

    #[test]
    fn ballistic_motion_death_boundary_and_reused_output() {
        let compiled = emitter().compile(&ParticleLimits::default()).unwrap();
        let mut output = compiled.particles_at(4).unwrap();
        assert_eq!(output.len(), 6);
        assert_eq!(output[0].age_frames, 4);
        assert_eq!(output[0].position, [7.0, 4.0]);
        assert_eq!(output[0].velocity, [1.0, 2.0]);
        assert_eq!(output[0].progress, 1.0);
        let capacity = output.capacity();
        compiled.evaluate_into(5, &mut output).unwrap();
        assert_eq!(output.len(), 4);
        assert_eq!(output[0].id.emission, 1);
        assert_eq!(output.capacity(), capacity);
        let mut finite = emitter();
        finite.emissions = Some(2);
        assert!(
            finite
                .compile(&ParticleLimits::default())
                .unwrap()
                .particles_at(7)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn huge_timeline_boundaries_work_limits_and_numerical_errors() {
        let mut source = emitter();
        source.start_frame = u64::MAX - 2;
        let compiled = source.compile(&ParticleLimits::default()).unwrap();
        assert!(compiled.particles_at(0).unwrap().is_empty());
        assert_eq!(compiled.particles_at(u64::MAX).unwrap().len(), 4);
        assert_eq!(
            compiled.particles_at(u64::MAX).unwrap()[2].birth_frame,
            u64::MAX
        );
        assert!(
            source
                .compile(&ParticleLimits {
                    max_active_particles: 3
                })
                .is_err()
        );
        source = emitter();
        source.interval_frames = u64::MAX;
        source.lifetime_frames = u64::MAX;
        assert_eq!(
            source
                .compile(&ParticleLimits::default())
                .unwrap()
                .particles_at(u64::MAX)
                .unwrap()
                .len(),
            2
        );
        source = emitter();
        source.lifetime_frames = u64::MAX;
        source.emissions = Some(1);
        source.acceleration = [f64::MAX, 0.0];
        let compiled = source.compile(&ParticleLimits::default()).unwrap();
        let mut output = compiled.particles_at(0).unwrap();
        assert!(compiled.evaluate_into(100, &mut output).is_err());
        assert!(output.is_empty());
        source.interval_frames = 0;
        assert!(source.compile(&ParticleLimits::default()).is_err());
    }

    #[test]
    fn seeded_variation_and_reversed_timeline_are_reproducible() {
        let mut source = emitter();
        source.position_spread = [10.0, 20.0];
        source.velocity_max = [3.0, 2.0];
        let compiled = source.compile(&ParticleLimits::default()).unwrap();
        let expected = compiled.particles_at(4).unwrap();
        assert_ne!(expected[0].position, expected[1].position);
        source.seed += 1;
        assert_ne!(
            expected,
            source
                .compile(&ParticleLimits::default())
                .unwrap()
                .particles_at(4)
                .unwrap()
        );
        let timeline = TimelineMapping {
            start_frame: 0,
            delay_frames: 0,
            stagger_frames: 0,
            duration_frames: 6,
            iterations: Some(1),
            direction: PlaybackDirection::Reverse,
        };
        for frame in 0..6 {
            let local = timeline.map(frame, 0).unwrap().unwrap().local_frame;
            assert_eq!(
                compiled.particles_at(local).unwrap(),
                compiled.particles_at(5 - frame).unwrap()
            );
        }
        assert_eq!(compiled.particles_at(4).unwrap(), expected);
        assert!(serde_json::from_str::<ParticleEmitter>(r#"{"seed":1,"extra":0}"#).is_err());
    }

    proptest! {
        #[test]
        fn random_seek_ids_ages_and_bounds(frame in any::<u64>(), seed in any::<u64>()) {
            let mut source = emitter();
            source.seed = seed;
            source.position_spread = [3.0, 5.0];
            source.acceleration = [0.0, 0.0];
            let compiled = source.compile(&ParticleLimits::default()).unwrap();
            let expected = compiled.particles_at(frame).unwrap();
            let _ = compiled.particles_at(u64::MAX).unwrap();
            prop_assert_eq!(compiled.particles_at(frame).unwrap(), expected.clone());
            prop_assert!(expected.len() <= 6);
            for particle in expected {
                prop_assert!(particle.age_frames < source.lifetime_frames);
                prop_assert_eq!(particle.birth_frame + particle.age_frames, frame);
                prop_assert!((0.0..=1.0).contains(&particle.progress));
            }
        }
    }
}
