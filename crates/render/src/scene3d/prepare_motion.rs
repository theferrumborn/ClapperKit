//! Motion sidecar aligned with the clipped camera geometry used by depth rendering.
use super::*;
use crate::scene3d::mesh::GeneratedMesh3d;
use rve_scene::texture3d::TextureBindings3d;

// Clipping carries the four next-frame homogeneous coordinates after the current attributes.
const MOTION_SCRATCH: u64 = (4 * size_of::<ClippedPolygon<24>>()
    + 12 * size_of::<ClipVertex<24>>()
    + 6 * size_of::<TransformedVertex3d>()
    + 2 * size_of::<ObjectTransform3d>()
    + 8192) as u64;

#[derive(Debug)]
pub struct PreparedMotion3d {
    passes: [Vec<[f32; 4]>; 4],
    stationary_triangles: [Vec<u8>; 4],
    pass_count: usize,
    scene_digest: blake3::Hash,
    stationary: bool,
    retained_bytes: u64,
    peak_preparation_bytes: u64,
    model_work: u64,
}

// Evaluation inputs share a bounded lifetime with this single sidecar traversal.
struct MotionTraversal<'a> {
    current: &'a EvaluatedSceneState3d<'a>,
    next: &'a EvaluatedSceneState3d<'a>,
    prepared: &'a PreparedScene3d,
    bindings: Option<&'a TextureBindings3d>,
    budget: PreparationBudget3d,
    fixed: u64,
    motion_index: usize,
}

impl PreparedMotion3d {
    /// The budget belongs exclusively to this sidecar and its temporary geometry.
    pub fn prepare(
        current: &EvaluatedSceneState3d<'_>,
        next: &EvaluatedSceneState3d<'_>,
        prepared: &PreparedScene3d,
        bindings: Option<&TextureBindings3d>,
        budget: PreparationBudget3d,
    ) -> Result<Self, PreparationError3d> {
        if !std::ptr::eq(current.source(), next.source()) || current.duration() != next.duration() {
            return Err(error(
                "motion",
                "motion states must share a source and duration",
            ));
        }
        if current.effective_lens().is_some() || next.effective_lens().is_some() {
            return Err(error("motion", "motion AOV requires a pinhole camera"));
        }
        if current.size() != prepared.size()
            || current.camera_pass_count() as usize != prepared.camera_passes().len()
            || current.objects().len() != next.objects().len()
        {
            return Err(error(
                "motion",
                "motion state and prepared camera layout differ",
            ));
        }
        let budget = PreparationBudget3d {
            remaining_bytes: budget.remaining_bytes.min(HARD_BYTES),
            remaining_model_work: budget.remaining_model_work.min(HARD_WORK),
        };
        // Geometry counters include two original preparation traversals. Doubling those
        // counters also covers both motion mesh poses and optional tangent deformation.
        // Pixel shading and shadow map areas are intentionally absent from this traversal.
        let admission = current.admission();
        let stats = prepared.stats();
        let geometry_work = [
            stats.generated_vertex_visits,
            stats.generated_triangle_visits,
            stats.skin_joint_visits,
            stats.skin_key_visits,
            stats.skin_influence_visits,
            stats.transformed_vertex_visits,
            stats.clipping_triangle_visits,
            stats.clipped_fan_visits,
        ]
        .into_iter()
        .try_fold(0, add)?;
        // Repeated mesh identity comparisons, next-pose projections, and material/UV
        // searches have bounded source counts and do not visit image pixels.
        let triangle_work = mul(
            admission.object_triangle_instances,
            add(8, mul(4, current.camera_pass_count())?)?,
        )?;
        let binding_count = bindings.map_or(0, |b| b.mesh_uvs.len() + b.normal_maps.len());
        let binding_work = mul(current.objects().len() as u64, binding_count as u64)?;
        let model_work = add(
            add(
                mul(geometry_work, 2)?,
                mul(admission.object_vertex_instances, 8)?,
            )?,
            add(triangle_work, binding_work)?,
        )?;
        if model_work > budget.remaining_model_work {
            return Err(error(
                "motion work",
                "motion preparation exceeds remaining work",
            ));
        }
        let mut result = Self {
            passes: std::array::from_fn(|_| Vec::new()),
            stationary_triangles: std::array::from_fn(|_| Vec::new()),
            pass_count: prepared.camera_passes().len(),
            scene_digest: prepared.digest(),
            stationary: current.sample() == next.sample(),
            retained_bytes: size_of::<Self>() as u64,
            peak_preparation_bytes: 0,
            model_work,
        };
        let requested =
            prepared
                .camera_passes()
                .iter()
                .try_fold(result.retained_bytes, |n, pass| {
                    add(
                        add(
                            n,
                            mul(pass.vertices().len() as u64, size_of::<[f32; 4]>() as u64)?,
                        )?,
                        (pass.vertices().len() / 3) as u64,
                    )
                })?;
        check_bytes(add(requested, MOTION_SCRATCH)?, budget)?;
        for (index, pass) in prepared.camera_passes().iter().enumerate() {
            if !pass.vertices().len().is_multiple_of(3) {
                return Err(error(
                    "motion allocation",
                    "camera vertices do not form triangles",
                ));
            }
            result.passes[index]
                .try_reserve_exact(pass.vertices().len())
                .map_err(|e| error("motion allocation", e.to_string()))?;
            // Check actual allocator capacities before reserving the next vector.
            result.retained_bytes = result.actual_retained_bytes()?;
            check_bytes(add(result.retained_bytes, MOTION_SCRATCH)?, budget)?;
            result.stationary_triangles[index]
                .try_reserve_exact(pass.vertices().len() / 3)
                .map_err(|e| error("motion allocation", e.to_string()))?;
            result.retained_bytes = result.actual_retained_bytes()?;
            check_bytes(add(result.retained_bytes, MOTION_SCRATCH)?, budget)?;
        }
        let fixed = add(result.retained_bytes, MOTION_SCRATCH)?;
        check_bytes(fixed, budget)?;
        result.peak_preparation_bytes = fixed;
        let base = if bindings.is_none() {
            14
        } else if bindings.is_some_and(|b| b.normal_maps.is_empty()) {
            16
        } else {
            20
        };
        let traversal = MotionTraversal {
            current,
            next,
            prepared,
            bindings,
            budget,
            fixed,
            motion_index: base,
        };
        match base {
            14 => result.populate::<18>(traversal)?,
            16 => result.populate::<20>(traversal)?,
            _ => result.populate::<24>(traversal)?,
        }
        for (sidecar, pass) in result.passes.iter().zip(prepared.camera_passes()) {
            if sidecar.len() != pass.vertices().len() {
                return Err(error(
                    "motion emission",
                    "motion and camera vertex counts differ",
                ));
            }
        }
        Ok(result)
    }

    fn actual_retained_bytes(&self) -> Result<u64, PreparationError3d> {
        let mut bytes = size_of::<Self>() as u64;
        for (values, stationary) in self.passes.iter().zip(&self.stationary_triangles) {
            bytes = add(
                bytes,
                mul(values.capacity() as u64, size_of::<[f32; 4]>() as u64)?,
            )?;
            bytes = add(bytes, stationary.capacity() as u64)?;
        }
        Ok(bytes)
    }

    pub fn triangle_stationary(&self, pass: usize, first_vertex: usize) -> Option<bool> {
        if pass >= self.pass_count || !first_vertex.is_multiple_of(3) {
            return None;
        }
        self.stationary_triangles[pass]
            .get(first_vertex / 3)
            .map(|&value| value != 0)
    }

    pub fn pass(&self, index: usize) -> Option<&[[f32; 4]]> {
        (index < self.pass_count).then(|| self.passes[index].as_slice())
    }
    pub fn matches(&self, prepared: &PreparedScene3d) -> bool {
        self.scene_digest == prepared.digest() && self.pass_count == prepared.camera_passes().len()
    }
    pub fn is_stationary(&self) -> bool {
        self.stationary
    }
    pub fn retained_bytes(&self) -> u64 {
        self.retained_bytes
    }
    pub fn peak_preparation_bytes(&self) -> u64 {
        self.peak_preparation_bytes
    }
    pub fn model_work(&self) -> u64 {
        self.model_work
    }

    fn populate<const N: usize>(
        &mut self,
        traversal: MotionTraversal<'_>,
    ) -> Result<(), PreparationError3d> {
        let MotionTraversal {
            current,
            next,
            prepared,
            bindings,
            budget,
            fixed,
            motion_index,
        } = traversal;
        let shadow = current.lights().iter().find_map(|light| light.shadow);
        let mut draw_cursors = [0_usize; 4];
        for (object, future) in current.objects().iter().zip(next.objects()) {
            if object.source_index != future.source_index
                || object.mesh_index != future.mesh_index
                || object.material_index != future.material_index
            {
                return Err(error("motion", "current and next object identities differ"));
            }
            let source = current.source();
            let mesh_source = source
                .meshes
                .get(object.mesh_index)
                .ok_or_else(|| error("motion mesh", "missing mesh"))?;
            let material = source
                .materials
                .get(object.material_index)
                .ok_or_else(|| error("motion material", "missing material"))?;
            let remaining = budget
                .remaining_bytes
                .checked_sub(fixed)
                .ok_or_else(|| error("motion budget", "no mesh allowance"))?;
            let make_mesh = |state: &EvaluatedSceneState3d<'_>,
                             available|
             -> Result<(GeneratedMesh3d, u64), PreparationError3d> {
                match &mesh_source.source {
                    MeshSource3d::SkinnedIndexed { skin, .. } => {
                        generate_animated_skinned_mesh_with_peak(
                            &mesh_source.source,
                            skin,
                            state.sample(),
                            state.duration(),
                            &SourceLimits3d::default(),
                            available,
                            "native.motion.mesh",
                        )
                        .map_err(|e| error("motion mesh", e.to_string()))
                    }
                    _ => {
                        let mesh = generate_mesh(
                            &mesh_source.source,
                            &SourceLimits3d::default(),
                            available,
                            "native.motion.mesh",
                        )
                        .map_err(|e| error("motion mesh", e.to_string()))?;
                        let peak = mesh.actual_owned_bytes();
                        Ok((mesh, peak))
                    }
                }
            };
            let (mesh, mesh_peak) = make_mesh(current, remaining)?;
            self.peak_preparation_bytes = self.peak_preparation_bytes.max(add(fixed, mesh_peak)?);
            // A non-skinned mesh is identical in both states; only the transform changes.
            let next_mesh = if matches!(&mesh_source.source, MeshSource3d::SkinnedIndexed { .. }) {
                let room = remaining
                    .checked_sub(mesh.actual_owned_bytes())
                    .ok_or_else(|| error("motion budget", "no next mesh allowance"))?;
                let (mesh2, peak) = make_mesh(next, room)?;
                self.peak_preparation_bytes = self
                    .peak_preparation_bytes
                    .max(add(add(fixed, mesh.actual_owned_bytes())?, peak)?);
                Some(mesh2)
            } else {
                None
            };
            let future_mesh = next_mesh.as_ref().unwrap_or(&mesh);
            if mesh.triangles() != future_mesh.triangles()
                || mesh.vertices().len() != future_mesh.vertices().len()
            {
                return Err(error(
                    "motion mesh",
                    "source topology differs across samples",
                ));
            }
            let current_transform =
                ObjectTransform3d::new(current.camera(), *object, shadow, current.size())
                    .map_err(|e| error("motion transform", e.to_string()))?;
            let next_transform = ObjectTransform3d::new(next.camera(), *future, None, next.size())
                .map_err(|e| error("motion transform", e.to_string()))?;
            let uv = bindings.and_then(|b| {
                b.mesh_uvs
                    .iter()
                    .find(|binding| binding.mesh == mesh_source.id)
            });
            let normal_mapped = motion_index == 20
                && bindings.is_some_and(|b| {
                    b.normal_maps
                        .iter()
                        .any(|binding| binding.material == material.id)
                });
            let mesh_bytes = add(
                mesh.actual_owned_bytes(),
                next_mesh
                    .as_ref()
                    .map_or(0, GeneratedMesh3d::actual_owned_bytes),
            )?;
            let deformed_tangents = if normal_mapped {
                if let MeshSource3d::SkinnedIndexed { skin, .. } = &mesh_source.source {
                    let uvs =
                        uv.ok_or_else(|| error("motion tangent", "missing tangent binding"))?;
                    let room = remaining
                        .checked_sub(mesh_bytes)
                        .ok_or_else(|| error("motion budget", "no tangent allowance"))?;
                    let (values, peak) = deform_skinned_tangents_with_peak(
                        skin,
                        &uvs.tangents,
                        current.sample(),
                        current.duration(),
                        room,
                    )
                    .map_err(|e| error("motion tangent", e.to_string()))?;
                    self.peak_preparation_bytes = self
                        .peak_preparation_bytes
                        .max(add(add(fixed, mesh_bytes)?, peak)?);
                    Some(values)
                } else {
                    None
                }
            } else {
                None
            };
            let cull_back = material.cull == CullMode3d::Back;
            let starts = self.passes.each_ref().map(Vec::len);
            for triangle in mesh.triangles() {
                let mut current_vertices = [None; 3];
                let mut next_clips = [[0.0; 4]; 3];
                let mut triangle_uv = [[0.0; 2]; 3];
                let mut triangle_tangent = [[1.0_f64, 0.0, 0.0, 1.0]; 3];
                for (i, &vertex_index) in triangle.iter().enumerate() {
                    let vertex_index = vertex_index as usize;
                    let vertex = *mesh
                        .vertices()
                        .get(vertex_index)
                        .ok_or_else(|| error("motion mesh", "triangle index missing"))?;
                    let future_vertex = *future_mesh
                        .vertices()
                        .get(vertex_index)
                        .ok_or_else(|| error("motion mesh", "future triangle index missing"))?;
                    current_vertices[i] = Some(
                        current_transform
                            .transform_vertex(vertex)
                            .map_err(|e| error("motion transform", e.to_string()))?,
                    );
                    next_clips[i] = next_transform
                        .transform_vertex(future_vertex)
                        .map_err(|e| error("motion transform", e.to_string()))?
                        .clip;
                    if let Some(binding) = uv {
                        triangle_uv[i] = *binding
                            .uv
                            .get(vertex_index)
                            .ok_or_else(|| error("motion UV", "triangle UV index missing"))?;
                        if normal_mapped {
                            let tangent = if let Some(values) = &deformed_tangents {
                                *values.get(vertex_index).ok_or_else(|| {
                                    error("motion tangent", "triangle tangent index missing")
                                })?
                            } else {
                                binding
                                    .tangents
                                    .get(vertex_index)
                                    .ok_or_else(|| {
                                        error("motion tangent", "triangle tangent index missing")
                                    })?
                                    .map(f64::from)
                            };
                            triangle_tangent[i] = current_transform
                                .transform_tangent(tangent)
                                .map_err(|e| error("motion tangent", e.to_string()))?;
                        }
                    }
                }
                let [Some(a), Some(b), Some(c)] = current_vertices else {
                    return Err(error(
                        "motion transform",
                        "missing transformed triangle vertex",
                    ));
                };
                let current_vertices = [a, b, c];
                let stationary = current_vertices.map(|vertex| vertex.clip) == next_clips;
                // One common scale retains perspective interpolation while bounding the sidecar.
                let scale = next_clips
                    .iter()
                    .flatten()
                    .map(|x| x.abs())
                    .fold(0.0_f64, f64::max);
                if !scale.is_finite() || scale == 0.0 {
                    return Err(error(
                        "motion projection",
                        "unprojectable next-frame triangle",
                    ));
                }
                for pass_index in 0..self.pass_count {
                    let jitter = if self.pass_count == 4 {
                        [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]][pass_index]
                    } else {
                        [0.5, 0.5]
                    };
                    let input = std::array::from_fn(|i| {
                        let vertex = current_vertices[i];
                        let mut clip = vertex.clip;
                        clip[0] += 2.0 * (0.5 - jitter[0]) / f64::from(current.size()[0]) * clip[3];
                        clip[1] -= 2.0 * (0.5 - jitter[1]) / f64::from(current.size()[1]) * clip[3];
                        let mut input =
                            clip_input::<N>(vertex, clip, triangle_uv[i], triangle_tangent[i]);
                        if motion_index == 20 {
                            input.attributes[16..20].copy_from_slice(&triangle_tangent[i]);
                        }
                        input.attributes[motion_index..motion_index + 4]
                            .copy_from_slice(&next_clips[i].map(|value| value / scale));
                        input
                    });
                    let polygon =
                        crate::scene3d::clip::clip_triangle_with_identity(input, motion_index)
                            .map_err(|e| error("motion clipping", e.to_string()))?;
                    for clipped in polygon.triangles() {
                        let maximum = clipped
                            .iter()
                            .flat_map(|v| v.clip)
                            .fold(0.0_f64, |maximum, value| maximum.max(value.abs()));
                        if maximum == 0.0 {
                            return Err(error("motion packing", "unprojectable clip triangle"));
                        }
                        let mut packed = [[0.0; 4]; 3];
                        for (out, vertex) in packed.iter_mut().zip(clipped) {
                            for (component, value) in out.iter_mut().zip(vertex.clip) {
                                *component = bounded_f32(value / maximum, 1.0, "motion clip")?;
                            }
                            if !(MIN_CLIP_W..=MAX_COMPONENT).contains(&out[3]) {
                                return Err(error(
                                    "motion packing",
                                    "clip W outside admitted range",
                                ));
                            }
                        }
                        let raster = packed.map(|clip| RasterVertex3d::<0> {
                            clip,
                            attributes: [],
                        });
                        if RasterTriangle3d::new(
                            raster,
                            current.size(),
                            current_transform.winding_reversed(),
                            cull_back,
                        )
                        .map_err(|e| error("motion raster", e.to_string()))?
                        .is_none()
                        {
                            continue;
                        }
                        let out = &mut self.passes[pass_index];
                        let original = prepared.camera_passes()[pass_index]
                            .vertices()
                            .get(out.len()..out.len() + 3)
                            .ok_or_else(|| error("motion alignment", "camera triangle absent"))?;
                        if original
                            .iter()
                            .zip(packed)
                            .any(|(old, new)| old.clip != new)
                        {
                            return Err(error(
                                "motion alignment",
                                "clipped camera geometry differs",
                            ));
                        }
                        if out
                            .len()
                            .checked_add(3)
                            .is_none_or(|len| len > out.capacity())
                        {
                            return Err(error(
                                "motion allocation",
                                "sidecar exceeds reserved vertices",
                            ));
                        }
                        let stationary_out = &mut self.stationary_triangles[pass_index];
                        if stationary_out.len() == stationary_out.capacity() {
                            return Err(error(
                                "motion allocation",
                                "triangle flags exceed reserved capacity",
                            ));
                        }
                        stationary_out.push(u8::from(stationary));
                        for vertex in clipped {
                            let mut next_clip = [0.0_f32; 4];
                            for (dst, value) in next_clip
                                .iter_mut()
                                .zip(&vertex.attributes[motion_index..motion_index + 4])
                            {
                                *dst = bounded_f32(*value, 1.0, "next motion clip")?;
                            }
                            out.push(next_clip);
                        }
                    }
                }
            }
            // Confirm each object's surviving vertices belong to the same current draw.
            for index in 0..self.pass_count {
                let end = self.passes[index].len();
                let start = starts[index];
                if end == start {
                    continue;
                }
                let draw = prepared.camera_passes()[index]
                    .draws()
                    .get(draw_cursors[index])
                    .ok_or_else(|| error("motion alignment", "camera draw absent"))?;
                let expected_id = u32::try_from(object.source_index)
                    .ok()
                    .and_then(|id| id.checked_add(1))
                    .ok_or_else(|| error("motion alignment", "object index exceeds u32"))?;
                if draw.object_id != expected_id
                    || draw.first_vertex as usize != start
                    || draw.vertex_count as usize != end - start
                {
                    return Err(error("motion alignment", "camera draw provenance differs"));
                }
                draw_cursors[index] += 1;
            }
        }
        for (index, cursor) in draw_cursors.into_iter().enumerate().take(self.pass_count) {
            if cursor != prepared.camera_passes()[index].draws().len() {
                return Err(error("motion alignment", "camera draw count differs"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_core::FrameSample;
    use rve_scene::{Content, parse_scene_bytes, scene3d_eval::sample_scene3d};

    #[test]
    fn orbit_geometry_alignment_and_stationary_triangles_are_bounded() {
        let project = parse_scene_bytes(include_bytes!(
            "../../../../examples/native3d-orbit/scene.json"
        ))
        .unwrap();
        let Content::Scene3d { scene } = &project.layers[0].content else {
            panic!("expected a native geometry layer");
        };
        let state = |frame| {
            sample_scene3d(
                scene,
                FrameSample::integer(frame),
                project.duration_frames,
                &SourceLimits3d::default(),
                "native.motion.test",
            )
            .unwrap()
        };
        let current = state(0);
        let next = state(1);
        let budget = PreparationBudget3d::default();
        let geometry = PreparedScene3d::prepare(&current, budget).unwrap();
        let moving = PreparedMotion3d::prepare(&current, &next, &geometry, None, budget).unwrap();
        assert!(moving.matches(&geometry));
        assert!(!moving.is_stationary());
        assert!(moving.peak_preparation_bytes() >= moving.retained_bytes());
        for (index, pass) in geometry.camera_passes().iter().enumerate() {
            assert_eq!(moving.pass(index).unwrap().len(), pass.vertices().len());
            assert!(
                (0..pass.vertices().len())
                    .step_by(3)
                    .any(|vertex| { moving.triangle_stationary(index, vertex) == Some(false) })
            );
        }
        let held = PreparedMotion3d::prepare(&current, &current, &geometry, None, budget).unwrap();
        assert!(held.is_stationary());
        for (index, pass) in geometry.camera_passes().iter().enumerate() {
            assert!(
                (0..pass.vertices().len())
                    .step_by(3)
                    .all(|vertex| { held.triangle_stationary(index, vertex) == Some(true) })
            );
        }
        assert!(held.triangle_stationary(0, 1).is_none());
        assert!(
            PreparedMotion3d::prepare(
                &current,
                &next,
                &geometry,
                None,
                PreparationBudget3d {
                    remaining_bytes: 1,
                    remaining_model_work: budget.remaining_model_work,
                }
            )
            .is_err()
        );
    }
}
