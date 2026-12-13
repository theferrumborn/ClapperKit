//! Cached analytical evaluation shared by CPU and GPU, without CPU-generated particle coverage.

use crate::{Affine, RenderError, Renderer};
use rve_animation::{CompiledEmitter, CompiledPath, MotionPath, ParticleEmitter, ParticleLimits};
use rve_scene::{
    FrameSample, Layer, MotionPathAnimation, ProceduralLimits, Transform, VisualView,
    particle_emitter_with_scene_seed,
};
use std::collections::HashMap;
use std::sync::Arc;

const MAX_PARTICLE_VERTICES: usize = 262_144;
const MAX_CACHED_PATH_BYTES: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub(super) struct ProceduralCache {
    pub(super) paths: HashMap<String, (MotionPath, Arc<CompiledPath>)>,
    path_bytes: usize,
    emitters: HashMap<String, (ParticleEmitter, Arc<CompiledEmitter>)>,
    particles: Vec<rve_animation::Particle>,
    sampled_particles: Vec<rve_animation::SampledParticle>,
}

impl Renderer {
    pub(super) fn layer_transform_key_sample(
        &mut self,
        layer: &Layer,
        sample: FrameSample,
        key: &str,
    ) -> Result<Transform, RenderError> {
        if sample.is_integral() {
            return self.layer_transform_key(layer, sample.whole(), key);
        }
        let mut transform = layer.evaluated_transform_sample(sample);
        if let Some(motion) = &layer.motion_path {
            let path = self.compiled_motion_path(motion, key)?;
            let local = layer.local_sample(sample).ok_or_else(|| {
                RenderError::Validation("inactive motion path sample clock".into())
            })?;
            let reversed = layer
                .timeline
                .as_ref()
                .map(|timeline| timeline.map_sample(sample, 16))
                .transpose()
                .map_err(procedural_error)?
                .flatten()
                .is_some_and(|mapped| mapped.reversed);
            let sampled = path
                .sample_timeline_at(rve_animation::TimelineSampleAt {
                    local,
                    iteration: 0,
                    reversed,
                    progress: motion.progress_sample(local),
                })
                .map_err(procedural_error)?;
            transform.x += sampled.position[0];
            transform.y += sampled.position[1];
            if motion.orient_to_path {
                transform.rotation_degrees += sampled.angle_degrees;
            }
        }
        Ok(transform)
    }

    fn compiled_motion_path(
        &mut self,
        motion: &MotionPathAnimation,
        key: &str,
    ) -> Result<Arc<CompiledPath>, RenderError> {
        if let Some((_, compiled)) = self
            .procedural
            .paths
            .get(key)
            .filter(|(path, _)| *path == motion.path)
        {
            return Ok(Arc::clone(compiled));
        }
        let limits = ProceduralLimits::default();
        let bytes = motion
            .estimated_cache_bytes(key.len(), &limits.path)
            .ok_or(RenderError::ResourceLimit("compiled motion path bytes"))?;
        if bytes > MAX_CACHED_PATH_BYTES {
            return Err(RenderError::ResourceLimit(
                "compiled motion path cache (32 MiB)",
            ));
        }
        if self.procedural.paths.len() >= limits.max_motion_paths
            || self.procedural.path_bytes + bytes > MAX_CACHED_PATH_BYTES
        {
            self.procedural.paths.clear();
            self.procedural.path_bytes = 0;
        }
        self.procedural.path_bytes += bytes;
        let compiled = Arc::new(
            motion
                .path
                .compile(&limits.path)
                .map_err(procedural_error)?,
        );
        self.procedural
            .paths
            .insert(key.into(), (motion.path.clone(), Arc::clone(&compiled)));
        Ok(compiled)
    }

    fn compiled_emitter(
        &mut self,
        scene: VisualView<'_>,
        key: &str,
        emitter: &ParticleEmitter,
    ) -> Result<Arc<CompiledEmitter>, RenderError> {
        let mixed = particle_emitter_with_scene_seed(emitter, scene.seed);
        if let Some((_, compiled)) = self
            .procedural
            .emitters
            .get(key)
            .filter(|(config, _)| *config == mixed)
        {
            return Ok(Arc::clone(compiled));
        }
        let limits = ProceduralLimits::default();
        let compiled = Arc::new(
            mixed
                .compile(&ParticleLimits {
                    max_active_particles: limits.max_active_particles,
                })
                .map_err(procedural_error)?,
        );
        if self.procedural.emitters.len() >= limits.max_emitters {
            self.procedural.emitters.clear();
        }
        self.procedural
            .emitters
            .insert(key.into(), (mixed, Arc::clone(&compiled)));
        Ok(compiled)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn particle_contours_view_sample(
        &mut self,
        scene: VisualView<'_>,
        key: &str,
        emitter: &ParticleEmitter,
        radius: f64,
        affine: Affine,
        sample: FrameSample,
    ) -> Result<Vec<Vec<(f64, f64)>>, RenderError> {
        if sample.is_integral() {
            return self.particle_contours_view(
                scene,
                key,
                emitter,
                radius,
                affine,
                sample.whole(),
            );
        }
        self.compiled_emitter(scene, key, emitter)?
            .evaluate_into_sample(sample, &mut self.procedural.sampled_particles)
            .map_err(procedural_error)?;
        // Position sampling is analytical; only contour tessellation is shared with integral frames.
        particle_contours(
            scene,
            radius,
            affine,
            self.procedural.sampled_particles.iter().map(|p| p.position),
            &mut self.frame_work,
        )
    }

    #[cfg(test)]
    pub(super) fn layer_transform(
        &mut self,
        layer: &Layer,
        frame: u64,
    ) -> Result<Transform, RenderError> {
        self.layer_transform_key(layer, frame, &crate::scoped_layer_key("root", &layer.id))
    }

    // Instance paths separate identical local IDs in motion-path caches.
    pub(super) fn layer_transform_key(
        &mut self,
        layer: &Layer,
        frame: u64,
        key: &str,
    ) -> Result<Transform, RenderError> {
        let mut transform = layer.evaluated_transform(frame);
        if let Some(motion) = &layer.motion_path {
            let path = self.compiled_motion_path(motion, key)?;
            let local_frame = layer
                .local_frame(frame)
                .ok_or_else(|| RenderError::Validation("inactive motion path clock".into()))?;
            let reversed = layer
                .timeline
                .as_ref()
                .map(|timeline| timeline.map(frame, 16))
                .transpose()
                .map_err(procedural_error)?
                .flatten()
                .is_some_and(|sample| sample.reversed);
            let sample = path
                .sample_timeline(rve_animation::TimelineSample {
                    local_frame,
                    iteration: 0,
                    reversed,
                    progress: motion.progress(local_frame),
                })
                .map_err(procedural_error)?;
            transform.x += sample.position[0];
            transform.y += sample.position[1];
            if motion.orient_to_path {
                transform.rotation_degrees += sample.angle_degrees;
            }
        }
        // Affine construction subsequently rejects nonfinite sums and nonrepresentable transforms.
        Ok(transform)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn particle_contours_view(
        &mut self,
        scene: VisualView<'_>,
        key: &str,
        emitter: &ParticleEmitter,
        radius: f64,
        affine: Affine,
        frame: u64,
    ) -> Result<Vec<Vec<(f64, f64)>>, RenderError> {
        let compiled = self.compiled_emitter(scene, key, emitter)?;
        compiled
            .evaluate_into(frame, &mut self.procedural.particles)
            .map_err(procedural_error)?;
        particle_contours(
            scene,
            radius,
            affine,
            self.procedural.particles.iter().map(|p| p.position),
            &mut self.frame_work,
        )
    }
}

fn particle_contours(
    scene: VisualView<'_>,
    radius: f64,
    affine: Affine,
    positions: impl Iterator<Item = [f64; 2]>,
    work: &mut crate::FrameWork,
) -> Result<Vec<Vec<(f64, f64)>>, RenderError> {
    let mut positions = positions.peekable();
    if positions.peek().is_none() {
        return Ok(Vec::new());
    }
    let source = tiny_skia::PathBuilder::from_circle(0.0, 0.0, radius as f32)
        .ok_or(RenderError::InvalidGeometry)?;
    let mut linear = affine;
    linear.x = 0.0;
    linear.y = 0.0;
    let template: Vec<_> = crate::geometry::flatten(&source, linear)?
        .into_iter()
        .filter_map(|segment| match segment {
            crate::geometry::Segment::Move(point) | crate::geometry::Segment::Line(point) => {
                Some(point)
            }
            crate::geometry::Segment::Close => None,
        })
        .collect();
    let bounds = template.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |mut bounds, point| {
            bounds[0] = bounds[0].min(point.0);
            bounds[1] = bounds[1].min(point.1);
            bounds[2] = bounds[2].max(point.0);
            bounds[3] = bounds[3].max(point.1);
            bounds
        },
    );
    let mut contours = Vec::new();
    let mut centers = std::collections::HashSet::new();
    let mut vertices = 0usize;
    for position in positions {
        let center = affine.point(position[0], position[1]);
        if !center.0.is_finite()
            || !center.1.is_finite()
            || !(center.0 as f32).is_finite()
            || !(center.1 as f32).is_finite()
        {
            return Err(RenderError::InvalidGeometry);
        }
        let bits = |value: f64| if value == 0.0 { 0 } else { value.to_bits() };
        // Identical centers produce identical geometry; collapse them before vector boolean work.
        if !centers.insert((bits(center.0), bits(center.1))) {
            continue;
        }
        // Cull geometrically invisible particles before allocating per-circle contour storage.
        if center.0 + bounds[2] <= 0.0
            || center.1 + bounds[3] <= 0.0
            || center.0 + bounds[0] >= f64::from(scene.width)
            || center.1 + bounds[1] >= f64::from(scene.height)
        {
            continue;
        }
        vertices = vertices
            .checked_add(template.len())
            .ok_or(RenderError::ResourceLimit("particle geometry vertices"))?;
        if vertices > MAX_PARTICLE_VERTICES {
            return Err(RenderError::ResourceLimit(
                "particle geometry vertices (262144 per content)",
            ));
        }
        contours.push(
            template
                .iter()
                .map(|point| (point.0 + center.0, point.1 + center.1))
                .collect(),
        );
    }
    work.particle_vertices = work.particle_vertices.saturating_add(vertices);
    if work.particle_vertices > 1_048_576 {
        return Err(RenderError::ResourceLimit(
            "expanded particle vertices (1048576 per frame)",
        ));
    }
    Ok(contours)
}

fn procedural_error(error: rve_animation::AnimationError) -> RenderError {
    RenderError::Procedural(error.to_string())
}
