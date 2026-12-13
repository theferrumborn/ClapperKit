//! Bounded schema-three motion paths and analytical particle configuration.

use crate::{Content, Scene, ValidationError};
use rve_animation::{Easing, MotionPath, ParticleEmitter, ParticleLimits, PathLimits, PathSegment};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MotionPathAnimation {
    /// Path sampled to position the layer.
    pub path: MotionPath,
    /// First frame of the path animation.
    pub start_frame: u64,
    /// Last frame of the path animation.
    pub end_frame: u64,
    #[serde(default)]
    /// Interpolation of progress along the path.
    pub easing: Easing,
    #[serde(default)]
    /// Rotate the layer to follow the path tangent.
    pub orient_to_path: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ProceduralLimits {
    pub max_emitters: usize,
    pub max_active_particles: usize,
    /// Conservative sum of emitter peaks, including inline masks and inactive windows.
    pub max_total_active_particles: usize,
    pub max_motion_paths: usize,
    pub max_compiled_path_bytes: usize,
    pub path: PathLimits,
}

impl Default for ProceduralLimits {
    fn default() -> Self {
        Self {
            max_emitters: 64,
            max_active_particles: 4096,
            max_total_active_particles: 8192,
            max_motion_paths: 64,
            max_compiled_path_bytes: 32 * 1024 * 1024,
            path: PathLimits::default(),
        }
    }
}

impl MotionPathAnimation {
    /// Conservative retained lookup/control storage, shared with the renderer's cache preflight.
    pub fn estimated_cache_bytes(&self, key_bytes: usize, limits: &PathLimits) -> Option<usize> {
        let entries = self
            .path
            .segments
            .iter()
            .try_fold(1usize, |count, segment| {
                count.checked_add(match segment {
                    PathSegment::Line { .. } => 1,
                    // Match the compiler's minimum cubic resolution in retained-memory admission.
                    PathSegment::CubicBezier { .. } => limits.effective_curve_steps() as usize,
                })
            })?;
        entries
            .checked_mul(32)?
            .checked_add(
                self.path
                    .segments
                    .len()
                    .checked_mul(std::mem::size_of::<PathSegment>())?
                    .checked_mul(2)?,
            )?
            .checked_add(key_bytes)?
            .checked_add(256)
    }

    pub fn progress(&self, local_frame: u64) -> f64 {
        use crate::sample::SceneTime;
        local_frame.progress(self)
    }

    pub fn progress_sample(&self, sample: crate::FrameSample) -> f64 {
        // Exact rational bracketing precedes relative floating-point easing.
        use crate::sample::SceneTime;
        sample.progress(self)
    }

    pub fn validate(&self, limits: &ProceduralLimits) -> Result<(), String> {
        if self.end_frame <= self.start_frame {
            return Err("motion path end_frame must exceed start_frame".into());
        }
        self.easing.validate()?;
        if self.path.segments.is_empty()
            || self.path.segments.len() > limits.path.max_segments
            || limits.path.samples_per_curve == 0
        {
            return Err("motion path segment count or curve sampling exceeds policy".into());
        }
        if !self.path.transform.matrix.iter().all(|v| v.is_finite()) {
            return Err("motion path matrix must be finite".into());
        }
        let mut entries = 1u128;
        let mut previous_end = None;
        for segment in &self.path.segments {
            let (start, end, controls, count) = match *segment {
                PathSegment::Line { start, end } => {
                    entries += 1;
                    (start, end, [start, end, end, end], 2)
                }
                PathSegment::CubicBezier {
                    start,
                    control1,
                    control2,
                    end,
                } => {
                    // Charge the same effective interval count the path compiler allocates.
                    entries += u128::from(limits.path.effective_curve_steps());
                    (start, end, [start, control1, control2, end], 4)
                }
            };
            if previous_end.is_some_and(|previous| previous != start) {
                return Err("motion path segments must connect in order".into());
            }
            if !controls[..count].iter().flatten().all(|v| v.is_finite()) {
                return Err("motion path controls must be finite".into());
            }
            previous_end = Some(end);
        }
        if entries > limits.path.max_lookup_entries as u128 {
            return Err("motion path lookup entries exceed policy".into());
        }
        Ok(())
    }
}

/// Mix only immutable scene/emitter seeds; random seeks and stable layer ordering cannot alter births.
pub fn particle_emitter_with_scene_seed(
    emitter: &ParticleEmitter,
    scene_seed: u64,
) -> ParticleEmitter {
    let mut mixed = emitter.clone();
    let mut value = scene_seed.wrapping_add(0x7265_6e64_6572_7061);
    // Wrapping is intentional counter-hash arithmetic, never timeline arithmetic.
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed.seed ^= value ^ (value >> 31);
    mixed
}

pub fn validate_procedural(
    scene: &Scene,
    limits: &ProceduralLimits,
) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();
    let mut emitters = 0usize;
    let mut paths = 0usize;
    let mut path_bytes = 0u128;
    let mut total_particles = 0u128;
    let mut fail = |path: String, message: String| errors.push(ValidationError { path, message });
    // Count every declared definition once; expansion work is admitted by the composition DAG.
    for (scope, layers) in std::iter::once((None, scene.layers.as_slice())).chain(
        scene
            .compositions
            .iter()
            .enumerate()
            .map(|(index, definition)| (Some(index), definition.layers.as_slice())),
    ) {
        for (index, layer) in layers.iter().enumerate() {
            let prefix = scope.map_or_else(
                || format!("layers[{index}]"),
                |scope| format!("compositions[{scope}].layers[{index}]"),
            );
            if let Some(motion) = &layer.motion_path {
                paths += 1;
                if let Err(message) = motion.validate(limits) {
                    fail(format!("{prefix}.motion_path"), message);
                } else if let Some(bytes) =
                    motion.estimated_cache_bytes(layer.id.len(), &limits.path)
                {
                    path_bytes += bytes as u128;
                } else {
                    fail(
                        format!("{prefix}.motion_path"),
                        "compiled path size overflows address space".into(),
                    );
                }
            }
            let mut contents = vec![(&layer.content, format!("{prefix}.content"))];
            if let Some(mask) = &layer.mask {
                contents.push((&mask.content, format!("{prefix}.mask.content")));
            }
            for (content, path) in contents {
                if let Content::Particles { emitter, radius } = content {
                    emitters += 1;
                    if !radius.is_finite() || *radius <= 0.0 || *radius > 1e9 {
                        fail(
                            format!("{path}.radius"),
                            "particle radius must be positive, finite and at most 1e9".into(),
                        );
                    }
                    if let Err(error) = emitter.compile(&ParticleLimits {
                        max_active_particles: limits.max_active_particles,
                    }) {
                        fail(format!("{path}.emitter"), error.to_string());
                    } else {
                        let reachable = u128::from(u64::MAX - emitter.start_frame)
                            / u128::from(emitter.interval_frames)
                            + 1;
                        let overlap = u128::from(emitter.lifetime_frames - 1)
                            / u128::from(emitter.interval_frames)
                            + 1;
                        total_particles += overlap
                            .min(reachable)
                            .min(emitter.emissions.map_or(u128::MAX, u128::from))
                            * u128::from(emitter.burst_count);
                    }
                }
            }
        }
    }
    for (path, count, limit) in [
        (
            "motion_path",
            paths as u128,
            limits.max_motion_paths as u128,
        ),
        (
            "particles.emitters",
            emitters as u128,
            limits.max_emitters as u128,
        ),
        (
            "particles.active",
            total_particles,
            limits.max_total_active_particles as u128,
        ),
        (
            "motion_path.bytes",
            path_bytes,
            limits.max_compiled_path_bytes as u128,
        ),
    ] {
        if count > limit {
            fail(
                path.into(),
                format!("procedural work limit exceeded: {count} > {limit}"),
            );
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_animation::{Affine2, PathSegment};
    use serde_json::json;

    fn motion() -> MotionPathAnimation {
        MotionPathAnimation {
            path: MotionPath {
                segments: vec![PathSegment::Line {
                    start: [0.0, 0.0],
                    end: [1.0, 0.0],
                }],
                transform: Affine2::default(),
            },
            start_frame: u64::MAX - 4,
            end_frame: u64::MAX,
            easing: Easing::Linear,
            orient_to_path: false,
        }
    }

    #[test]
    fn procedural_motion_range_validation_and_strict_wire_fields() {
        let mut value = motion();
        value.validate(&ProceduralLimits::default()).unwrap();
        assert_eq!(value.progress(u64::MAX - 2), 0.5);
        assert_eq!(value.progress(0), 0.0);
        assert_eq!(value.progress(u64::MAX), 1.0);
        assert_eq!(
            value.estimated_cache_bytes(1, &PathLimits::default()),
            Some(32 * 2 + std::mem::size_of::<PathSegment>() * 2 + 257)
        );
        assert!(
            value
                .validate(&ProceduralLimits {
                    path: PathLimits {
                        max_lookup_entries: 1,
                        ..PathLimits::default()
                    },
                    ..ProceduralLimits::default()
                })
                .is_err()
        );
        value.end_frame = value.start_frame;
        assert!(value.validate(&ProceduralLimits::default()).is_err());
        value = motion();
        value.path.segments.push(PathSegment::Line {
            start: [2.0, 0.0],
            end: [3.0, 0.0],
        });
        assert!(value.validate(&ProceduralLimits::default()).is_err());
        value = motion();
        value.path.transform.matrix[0] = f64::NAN;
        assert!(value.validate(&ProceduralLimits::default()).is_err());
        let mut wire = serde_json::to_value(motion()).unwrap();
        wire["unknown"] = json!(true);
        assert!(serde_json::from_value::<MotionPathAnimation>(wire).is_err());
    }

    #[test]
    fn particle_content_and_mask_share_emitter_and_aggregate_work_caps() {
        let emitter = json!({"seed":1,"start_frame":0,"interval_frames":1,"burst_count":2,"lifetime_frames":1,
            "emissions":null,"origin":[0.0,0.0],"position_spread":[1.0,1.0],"velocity_min":[0.0,0.0],
            "velocity_max":[1.0,1.0],"acceleration":[0.0,0.0]});
        let content = json!({"type":"particles","emitter":emitter,"radius":1.0});
        let scene:Scene=serde_json::from_value(json!({"schema_version":3,"name":"limits","width":16,"height":16,
            "fps":{"numerator":60,"denominator":1},"duration_frames":u64::MAX,"background":[0.0,0.0,0.0,0.0],"fonts":[],
            "layers":[{"id":"p","content":content,"color":[1.0,1.0,1.0,1.0],"mask":{"content":content}}]})).unwrap();
        validate_procedural(&scene, &ProceduralLimits::default()).unwrap();
        let mut with_path = scene.clone();
        with_path.layers[0].motion_path = Some(motion());
        assert!(
            validate_procedural(
                &with_path,
                &ProceduralLimits {
                    max_compiled_path_bytes: 1,
                    ..ProceduralLimits::default()
                }
            )
            .is_err()
        );
        // Aggregate admission must charge the compiler's effective three cubic intervals.
        let mut cubic = motion();
        cubic.path.segments = vec![PathSegment::CubicBezier {
            start: [0.0, 0.0],
            control1: [1.0, 0.0],
            control2: [-1.0, 0.0],
            end: [0.0, 0.0],
        }];
        let mut low = ProceduralLimits::default();
        low.path.samples_per_curve = 1;
        low.path.max_lookup_entries = 3;
        assert!(cubic.validate(&low).is_err());
        low.path.max_lookup_entries = 4;
        cubic.validate(&low).unwrap();
        let bytes = cubic.estimated_cache_bytes(1, &low.path).unwrap();
        assert_eq!(bytes, 32 * 4 + std::mem::size_of::<PathSegment>() * 2 + 257);
        with_path.layers[0].motion_path = Some(cubic);
        low.max_compiled_path_bytes = bytes - 1;
        assert!(validate_procedural(&with_path, &low).is_err());
        low.max_compiled_path_bytes = bytes;
        validate_procedural(&with_path, &low).unwrap();
        assert!(
            validate_procedural(
                &scene,
                &ProceduralLimits {
                    max_emitters: 1,
                    ..ProceduralLimits::default()
                }
            )
            .is_err()
        );
        assert!(
            validate_procedural(
                &scene,
                &ProceduralLimits {
                    max_active_particles: 1,
                    ..ProceduralLimits::default()
                }
            )
            .is_err()
        );
        assert!(
            validate_procedural(
                &scene,
                &ProceduralLimits {
                    max_total_active_particles: 3,
                    ..ProceduralLimits::default()
                }
            )
            .is_err()
        );
        let original: ParticleEmitter = serde_json::from_value(emitter).unwrap();
        let a = particle_emitter_with_scene_seed(&original, 7)
            .compile(&ParticleLimits::default())
            .unwrap()
            .particles_at(0)
            .unwrap();
        let b = particle_emitter_with_scene_seed(&original, 8)
            .compile(&ParticleLimits::default())
            .unwrap()
            .particles_at(0)
            .unwrap();
        assert_ne!(a, b);
        assert_eq!(
            a,
            particle_emitter_with_scene_seed(&original, 7)
                .compile(&ParticleLimits::default())
                .unwrap()
                .particles_at(0)
                .unwrap()
        );
    }
}
