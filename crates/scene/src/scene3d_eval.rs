// Pose evaluation consumes an already-remapped source clock; it never retimes visibility.
use crate::scene3d::{
    Axis3d, AxisTrack3d, Projection3d, PunctualEmitter3d, QuaternionKeyframe3d, Scene3d, Shadow3d,
    ShadowFilter3d, SourceAdmission3d, SourceLimits3d, SpatialSamples3d, Transform3d,
    TransformAnimation3d,
};
use rve_animation::{Easing, evaluate_keyframes_sample};
use rve_core::{
    FrameSample,
    math3d::{Mat4, MathError, Quat, Vec3},
    skinning::{SkinJoint, build_palette_with_peak},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluationError3d {
    pub path: String,
    pub sample: FrameSample,
    pub message: String,
}
impl std::fmt::Display for EvaluationError3d {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} at sample {}: {}",
            self.path, self.sample, self.message
        )
    }
}
impl std::error::Error for EvaluationError3d {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedPose3d {
    pub translation: [f64; 3],
    pub rotation: Quat,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedTransform3d {
    pub pose: EvaluatedPose3d,
    pub scale: [f64; 3],
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedObjectState3d {
    pub source_index: usize,
    pub mesh_index: usize,
    pub material_index: usize,
    pub transform: EvaluatedTransform3d,
    pub casts_shadow: bool,
    pub receives_shadow: bool,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedCameraState3d {
    pub pose: EvaluatedPose3d,
    pub projection: Projection3d,
    pub near: f64,
    pub far: f64,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedShadowState3d {
    pub origin: [f64; 3],
    pub rotation: Quat,
    pub vertical_span: f64,
    pub near: f64,
    pub far: f64,
    pub resolution: u32,
    pub bias_ndc: f64,
    pub filter: ShadowFilter3d,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvaluatedDirectionalLightState3d {
    pub source_index: usize,
    // Punctual positions are authored in world coordinates.
    pub emitter: Option<PunctualEmitter3d>,
    pub rotation: Quat,
    // Rotated local +Z is surface-to-light; the shared shadow camera looks along -Z.
    pub direction: [f64; 3],
    pub linear_rgb: [f32; 3],
    pub intensity: f64,
    pub shadow: Option<EvaluatedShadowState3d>,
}

// Indices are anchored to this borrowed source. Large geometry and material arrays stay there.
// No Clone or raw-source equality/hash: diagnostics and future keys are not effective pixels.
#[derive(Debug)]
pub struct EvaluatedSceneState3d<'a> {
    source: &'a Scene3d,
    sample: FrameSample,
    duration: u64,
    admission: SourceAdmission3d,
    camera: EvaluatedCameraState3d,
    effective_lens: Option<crate::scene3d::DepthOfField3d>,
    objects: Vec<EvaluatedObjectState3d>,
    lights: Vec<EvaluatedDirectionalLightState3d>,
    owned_bytes: usize,
}
impl<'a> EvaluatedSceneState3d<'a> {
    pub fn source(&self) -> &'a Scene3d {
        self.source
    }
    pub fn sample(&self) -> FrameSample {
        self.sample
    }
    pub fn duration(&self) -> u64 {
        self.duration
    }
    pub fn admission(&self) -> SourceAdmission3d {
        self.admission
    }
    pub fn size(&self) -> [u32; 2] {
        [self.source.width, self.source.height]
    }
    pub fn clear_rgba(&self) -> [f32; 4] {
        self.source.clear_rgba
    }
    pub fn samples(&self) -> SpatialSamples3d {
        self.source.samples
    }
    // Lens samples replace neither shutter samples nor spatial samples.
    // Post-process depth-buffer DOF runs in a single geometry pass.
    pub fn camera_pass_count(&self) -> u64 {
        if self
            .source
            .camera
            .depth_of_field
            .is_some_and(|l| !l.post_process)
        {
            4
        } else {
            self.source.samples.count()
        }
    }
    pub fn ambient_rgb(&self) -> [f32; 3] {
        self.source.ambient_rgb
    }
    pub fn camera(&self) -> EvaluatedCameraState3d {
        self.camera
    }
    /// Lens at this exact sample, including the optional tracked focus plane.
    pub fn effective_lens(&self) -> Option<crate::scene3d::DepthOfField3d> {
        self.effective_lens
    }
    pub fn objects(&self) -> &[EvaluatedObjectState3d] {
        &self.objects
    }
    pub fn lights(&self) -> &[EvaluatedDirectionalLightState3d] {
        &self.lights
    }
    // Includes the owner header and actual Vec capacity, excludes borrowed data/allocator metadata.
    pub fn owned_bytes(&self) -> usize {
        self.owned_bytes
    }
}

fn error(path: &str, sample: FrameSample, message: impl Into<String>) -> EvaluationError3d {
    EvaluationError3d {
        path: path.into(),
        sample,
        message: message.into(),
    }
}
fn math<T>(
    value: Result<T, MathError>,
    path: &str,
    sample: FrameSample,
) -> Result<T, EvaluationError3d> {
    value.map_err(|cause| error(path, sample, cause.to_string()))
}
fn finite(value: f64, path: &str, sample: FrameSample) -> Result<f64, EvaluationError3d> {
    if value.is_finite() {
        // Signed zero has no physical distinction and must not split prepared pose identity.
        Ok(if value == 0.0 { 0.0 } else { value })
    } else {
        Err(error(path, sample, "sampled value must be finite"))
    }
}
fn sample_axes(
    mut base: [f64; 3],
    tracks: &[AxisTrack3d],
    sample: FrameSample,
    path: &str,
) -> Result<[f64; 3], EvaluationError3d> {
    for track in tracks {
        let index = match track.axis {
            Axis3d::X => 0,
            Axis3d::Y => 1,
            Axis3d::Z => 2,
        };
        // Scalar channels replace the authored axis and reuse the complete existing easing contract.
        base[index] = evaluate_keyframes_sample(&track.keyframes, sample);
    }
    for (index, value) in base.iter_mut().enumerate() {
        *value = finite(*value, &format!("{path}[{index}]"), sample)?;
    }
    Ok(base)
}
fn sample_rotation(
    base: [f64; 4],
    keys: &[QuaternionKeyframe3d],
    sample: FrameSample,
    path: &str,
) -> Result<Quat, EvaluationError3d> {
    let Some(first) = keys.first() else {
        return math(Quat::normalized_xyzw(base), path, sample);
    };
    if sample <= FrameSample::integer(first.frame) {
        return math(Quat::normalized_xyzw(first.value_xyzw), path, sample);
    }
    let next = keys.partition_point(|key| FrameSample::integer(key.frame) <= sample);
    let left = &keys[next - 1];
    let start = math(Quat::normalized_xyzw(left.value_xyzw), path, sample)?;
    if next == keys.len() || matches!(left.easing, Easing::Step) {
        // Exact interval/Step decisions precede any floating ratio, even immediately before u64::MAX.
        return Ok(start);
    }
    let right = &keys[next];
    let end = math(Quat::normalized_xyzw(right.value_xyzw), path, sample)?;
    let eased = finite(
        left.easing
            .evaluate(sample.ratio_between(left.frame, right.frame)),
        path,
        sample,
    )?;
    // Admission permits only bounded quaternion easing. This tolerance repairs arithmetic roundoff
    // in its output, never clock boundaries or physical scalar overshoot.
    let roundoff = 16.0 * f64::EPSILON;
    if !(-roundoff..=1.0 + roundoff).contains(&eased) {
        return Err(error(
            path,
            sample,
            "bounded quaternion easing escaped [0, 1]",
        ));
    }
    math(start.slerp(end, eased.clamp(0.0, 1.0)), path, sample)
}
fn reserve<T>(count: usize, path: &str, sample: FrameSample) -> Result<Vec<T>, EvaluationError3d> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|cause| error(path, sample, cause.to_string()))?;
    Ok(values)
}

/// Sample the pose and projection of a validated camera without rebuilding
/// the object and light arrays. The path points to the camera itself.
pub fn sample_camera3d(
    camera: &crate::scene3d::Camera3d,
    sample: FrameSample,
    path: &str,
) -> Result<EvaluatedCameraState3d, EvaluationError3d> {
    Ok(EvaluatedCameraState3d {
        pose: EvaluatedPose3d {
            translation: sample_axes(
                camera.pose.translation,
                &camera.animations.translation,
                sample,
                &format!("{path}.pose.translation"),
            )?,
            rotation: sample_rotation(
                camera.pose.rotation_xyzw,
                &camera.animations.rotation,
                sample,
                &format!("{path}.pose.rotation_xyzw"),
            )?,
        },
        projection: camera.projection,
        near: camera.near,
        far: camera.far,
    })
}

pub fn sample_scene3d<'a>(
    source: &'a Scene3d,
    sample: FrameSample,
    duration: u64,
    limits: &SourceLimits3d,
    path: &str,
) -> Result<EvaluatedSceneState3d<'a>, EvaluationError3d> {
    // Validate the entire declaration, including unused meshes and tracks, before state allocation.
    let admission = source
        .validate_source(duration, limits, path)
        .map_err(|cause| EvaluationError3d {
            path: cause.path,
            sample,
            message: cause.message,
        })?;
    let camera_path = format!("{path}.camera");
    let camera = sample_camera3d(&source.camera, sample, &camera_path)?;
    let mut objects = reserve(source.objects.len(), &format!("{path}.objects"), sample)?;
    for (source_index, object) in source.objects.iter().enumerate() {
        let object_path = format!("{path}.objects[{source_index}]");
        let scale_path = format!("{object_path}.transform.scale");
        let scale = sample_axes(
            object.transform.scale,
            &object.animations.scale,
            sample,
            &scale_path,
        )?;
        if let Some(index) = scale.iter().position(|value| *value == 0.0) {
            return Err(error(
                &format!("{scale_path}[{index}]"),
                sample,
                "sampled scale must be nonzero",
            ));
        }
        let mesh_index = source
            .meshes
            .iter()
            .position(|mesh| mesh.id == object.mesh)
            .ok_or_else(|| {
                error(
                    &format!("{object_path}.mesh"),
                    sample,
                    "missing admitted mesh",
                )
            })?;
        let material_index = source
            .materials
            .iter()
            .position(|material| material.id == object.material)
            .ok_or_else(|| {
                error(
                    &format!("{object_path}.material"),
                    sample,
                    "missing admitted material",
                )
            })?;
        objects.push(EvaluatedObjectState3d {
            source_index,
            mesh_index,
            material_index,
            transform: EvaluatedTransform3d {
                pose: EvaluatedPose3d {
                    translation: sample_axes(
                        object.transform.translation,
                        &object.animations.translation,
                        sample,
                        &format!("{object_path}.transform.translation"),
                    )?,
                    rotation: sample_rotation(
                        object.transform.rotation_xyzw,
                        &object.animations.rotation,
                        sample,
                        &format!("{object_path}.transform.rotation_xyzw"),
                    )?,
                },
                scale,
            },
            casts_shadow: object.casts_shadow,
            receives_shadow: object.receives_shadow,
        });
    }
    let mut effective_lens = source.camera.depth_of_field;
    if let Some(id) = source.camera.focus_object.as_deref() {
        let focus_path = format!("{camera_path}.focus_object");
        let index = source
            .objects
            .iter()
            .position(|object| object.id == id)
            .ok_or_else(|| error(&focus_path, sample, "focus object disappeared"))?;
        let target = objects
            .get(index)
            .ok_or_else(|| error(&focus_path, sample, "focus object was not evaluated"))?;
        // Camera forward is rotated local -Z. Axial depth, not distance, defines the focus plane.
        let target_point = math(
            Vec3::new(target.transform.pose.translation),
            &focus_path,
            sample,
        )?;
        let eye = math(Vec3::new(camera.pose.translation), &focus_path, sample)?;
        let forward = math(
            Vec3::new([0.0, 0.0, -1.0]).and_then(|axis| camera.pose.rotation.rotate(axis)),
            &focus_path,
            sample,
        )?;
        let offset = math(target_point.checked_sub(eye), &focus_path, sample)?;
        let distance = math(offset.dot(forward), &focus_path, sample)?;
        if distance <= camera.near || distance >= camera.far {
            return Err(error(
                &focus_path,
                sample,
                "tracked focus is behind or outside camera clipping planes",
            ));
        }
        let lens = effective_lens.as_mut().ok_or_else(|| {
            error(
                &focus_path,
                sample,
                "focus tracking requires depth of field",
            )
        })?;
        lens.focus_distance = distance;
    }
    let mut lights = reserve(source.lights.len(), &format!("{path}.lights"), sample)?;
    for (source_index, light) in source.lights.iter().enumerate() {
        let light_path = format!("{path}.lights[{source_index}]");
        let rotation = sample_rotation(
            light.rotation_xyzw,
            &light.rotation_keys,
            sample,
            &format!("{light_path}.rotation_xyzw"),
        )?;
        let intensity_path = format!("{light_path}.intensity");
        let intensity = finite(
            if light.intensity_keys.is_empty() {
                light.intensity
            } else {
                evaluate_keyframes_sample(&light.intensity_keys, sample)
            },
            &intensity_path,
            sample,
        )?;
        if !(0.0..=64.0).contains(&intensity) {
            return Err(error(
                &intensity_path,
                sample,
                "sampled intensity must be in [0, 64]",
            ));
        }
        let local_z = math(Vec3::new([0.0, 0.0, 1.0]), &light_path, sample)?;
        let direction = math(rotation.rotate(local_z), &light_path, sample)?.to_array();
        let shadow = match &light.shadow {
            Shadow3d::None {} => None,
            Shadow3d::Orthographic {
                origin,
                origin_translation_tracks,
                vertical_span,
                near,
                far,
                resolution,
                bias_ndc,
                filter,
            } => Some(EvaluatedShadowState3d {
                origin: sample_axes(
                    *origin,
                    origin_translation_tracks,
                    sample,
                    &format!("{light_path}.shadow.origin"),
                )?,
                // Copy the very same canonical quaternion; no second light/shadow orientation exists.
                rotation,
                vertical_span: *vertical_span,
                near: *near,
                far: *far,
                resolution: *resolution,
                bias_ndc: *bias_ndc,
                filter: *filter,
            }),
        };
        // Easing may overshoot valid keys, so guard the evaluated position too.
        let mut emitter = light.emitter;
        if let Some(
            PunctualEmitter3d::Point { position, .. } | PunctualEmitter3d::Spot { position, .. },
        ) = &mut emitter
        {
            let position_path = format!("{light_path}.emitter.position");
            *position = sample_axes(*position, &light.position_tracks, sample, &position_path)?;
            if position.iter().any(|value| value.abs() > 1.0e12) {
                return Err(error(
                    &position_path,
                    sample,
                    "sampled point or spot coordinate exceeds +/-1e12",
                ));
            }
        }
        lights.push(EvaluatedDirectionalLightState3d {
            source_index,
            emitter,
            rotation,
            direction,
            linear_rgb: light.linear_rgb,
            intensity,
            shadow,
        });
    }
    let owned_bytes = objects
        .capacity()
        .checked_mul(std::mem::size_of::<EvaluatedObjectState3d>())
        .and_then(|bytes| {
            lights
                .capacity()
                .checked_mul(std::mem::size_of::<EvaluatedDirectionalLightState3d>())
                .and_then(|light_bytes| bytes.checked_add(light_bytes))
        })
        .and_then(|bytes| bytes.checked_add(std::mem::size_of::<EvaluatedSceneState3d<'_>>()))
        .ok_or_else(|| error(path, sample, "evaluated state byte count overflow"))?;
    Ok(EvaluatedSceneState3d {
        source,
        sample,
        duration,
        admission,
        camera,
        effective_lens,
        objects,
        lights,
        owned_bytes,
    })
}

/// Programmatic joint input for the future scene binding; this is not a scene wire format.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimatedSkinJoint3d {
    // Roots must be authored explicitly as null, not inferred from an absent field.
    #[serde(deserialize_with = "required_skin_parent")]
    #[schemars(required, schema_with = "skin_parent_schema")]
    /// Index of the parent joint, or null for a root.
    pub parent: Option<usize>,
    /// Joint rest transform in parent coordinates.
    pub transform: Transform3d,
    /// Animated joint transform tracks.
    pub animations: TransformAnimation3d,
    // Column-major inverse bind maps mesh bind space into this joint's bind space.
    /// Column-major inverse bind matrix from mesh space to joint space.
    pub inverse_bind: [f64; 16],
}

fn skin_parent_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // The field is required but null remains the explicit root marker.
    schemars::json_schema!({"type":["integer","null"],"minimum":0})
}

fn required_skin_parent<'de, D>(deserializer: D) -> Result<Option<usize>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(deserializer)
}

/// Sample the existing 3D clock and build an ordered mesh-space skin palette.
///
/// The budget covers sampled joint capacity and the palette builder's output and
/// scratch allocations while they overlap. It excludes the caller-owned source,
/// allocator metadata and diagnostic/validation temporaries. Allocator over-reservation
/// can transiently exceed the budget before its capacity is rejected. A finite affine
/// inverse bind may be singular; palette success does not guarantee usable normals.
/// This API is not wired to Scene3d.
pub fn sample_skin_palette3d(
    joints: &[AnimatedSkinJoint3d],
    sample: FrameSample,
    duration: u64,
    limits: &SourceLimits3d,
    max_owned_bytes: usize,
    path: &str,
) -> Result<Vec<Mat4>, EvaluationError3d> {
    sample_skin_palette3d_with_peak(joints, sample, duration, limits, max_owned_bytes, path)
        .map(|(palette, _)| palette)
}

/// Sample a palette and report the sampled-joint plus palette/scratch capacity peak.
/// Diagnostic/validation temporaries, allocator metadata and borrowed source are excluded.
pub fn sample_skin_palette3d_with_peak(
    joints: &[AnimatedSkinJoint3d],
    sample: FrameSample,
    duration: u64,
    limits: &SourceLimits3d,
    max_owned_bytes: usize,
    path: &str,
) -> Result<(Vec<Mat4>, usize), EvaluationError3d> {
    limits
        .validate(path)
        .map_err(|cause| error(&cause.path, sample, cause.message))?;
    // The owner duration bounds declared keys, while a remapped source clock may
    // legitimately exceed it and hold the last pose, just like ordinary 3D.
    if duration == 0 || joints.is_empty() || joints.len() > 1024 {
        return Err(error(
            path,
            sample,
            "skin requires 1..=1024 joints and a positive owner duration",
        ));
    }
    let mut admitted = SourceAdmission3d::default();
    // Validate every source joint and animation before reserving the sampled joint table.
    for (index, joint) in joints.iter().enumerate() {
        let p = format!("{path}.joints[{index}]");
        crate::scene3d::transform3d(&joint.transform, &format!("{p}.transform"))
            .map_err(|cause| error(&cause.path, sample, cause.message))?;
        for (tracks, scale, name) in [
            (&joint.animations.translation, false, "translation"),
            (&joint.animations.scale, true, "scale"),
        ] {
            crate::scene3d::scalar_tracks3d(
                tracks,
                scale,
                duration,
                limits,
                &mut admitted,
                &format!("{p}.animations.{name}"),
            )
            .map_err(|cause| error(&cause.path, sample, cause.message))?;
        }
        crate::scene3d::rotation_keys3d(
            &joint.animations.rotation,
            duration,
            limits,
            &mut admitted,
            &format!("{p}.animations.rotation"),
        )
        .map_err(|cause| error(&cause.path, sample, cause.message))?;
        let inverse = joint.inverse_bind;
        if !inverse.iter().all(|value| value.is_finite())
            || inverse[3] != 0.0
            || inverse[7] != 0.0
            || inverse[11] != 0.0
            || inverse[15] != 1.0
        {
            return Err(error(
                &format!("{p}.inverse_bind"),
                sample,
                "inverse bind must be finite and affine",
            ));
        }
    }
    let minimum = joints
        .len()
        .checked_mul(std::mem::size_of::<SkinJoint>())
        .ok_or_else(|| error(path, sample, "skin byte count overflow"))?;
    if minimum > max_owned_bytes {
        return Err(error(path, sample, "sampled skin joint budget exceeded"));
    }
    let mut sampled = reserve::<SkinJoint>(joints.len(), path, sample)?;
    let sampled_bytes = sampled
        .capacity()
        .checked_mul(std::mem::size_of::<SkinJoint>())
        .ok_or_else(|| error(path, sample, "skin byte count overflow"))?;
    let remaining = max_owned_bytes
        .checked_sub(sampled_bytes)
        .ok_or_else(|| error(path, sample, "sampled skin joint budget exceeded"))?;
    for (index, joint) in joints.iter().enumerate() {
        let p = format!("{path}.joints[{index}]");
        let translation = sample_axes(
            joint.transform.translation,
            &joint.animations.translation,
            sample,
            &format!("{p}.translation"),
        )?;
        let scale = sample_axes(
            joint.transform.scale,
            &joint.animations.scale,
            sample,
            &format!("{p}.scale"),
        )?;
        let rotation = sample_rotation(
            joint.transform.rotation_xyzw,
            &joint.animations.rotation,
            sample,
            &format!("{p}.rotation"),
        )?;
        let local = math(
            Vec3::new(translation)
                .and_then(|t| Vec3::new(scale).and_then(|s| Mat4::trs(t, rotation, s))),
            &p,
            sample,
        )?;
        let inverse_bind = math(
            Mat4::from_columns(joint.inverse_bind),
            &format!("{p}.inverse_bind"),
            sample,
        )?;
        sampled.push(SkinJoint {
            parent: joint.parent,
            local,
            inverse_bind,
        });
    }
    let (palette, palette_peak) = build_palette_with_peak(&sampled, remaining)
        .map_err(|cause| error(path, sample, cause.to_string()))?;
    // The sampled joint table overlaps all palette-builder allocations until return.
    let peak = sampled_bytes
        .checked_add(palette_peak)
        .ok_or_else(|| error(path, sample, "skin byte count overflow"))?;
    Ok((palette, peak))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::{
        AlphaMode3d, Camera3d, CullMode3d, DirectionalLight3d, Material3d, Mesh3d, MeshSource3d,
        Object3d, Pose3d, PoseAnimation3d, Transform3d, TransformAnimation3d,
    };
    use rve_animation::Keyframe;

    fn fixture() -> Scene3d {
        Scene3d {
            environment_asset: None,
            width: 16,
            height: 16,
            clear_rgba: [0.2, 0.3, 0.4, 0.5],
            samples: SpatialSamples3d::Center,
            meshes: vec![Mesh3d {
                id: "mesh".into(),
                source: MeshSource3d::Box { size: [1.0; 3] },
            }],
            materials: vec![Material3d {
                pbr: None,
                id: "material".into(),
                base_rgba: [1.0; 4],
                alpha: AlphaMode3d::Opaque {},
                diffuse: 1.0,
                specular_rgb: [0.0; 3],
                shininess: 1.0,
                cull: CullMode3d::Back,
            }],
            objects: vec![Object3d {
                id: "object".into(),
                mesh: "mesh".into(),
                material: "material".into(),
                transform: Transform3d {
                    translation: [100.0, 2.0, 3.0],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                },
                animations: TransformAnimation3d {
                    translation: vec![],
                    scale: vec![],
                    rotation: vec![],
                },
                casts_shadow: true,
                receives_shadow: true,
            }],
            camera: Camera3d {
                focus_object: None,
                depth_of_field: None,
                atmosphere: None,
                pose: Pose3d {
                    translation: [0.0, 0.0, 5.0],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                animations: PoseAnimation3d {
                    translation: vec![],
                    rotation: vec![],
                },
                projection: Projection3d::Perspective {
                    vertical_fov_degrees: 60.0,
                },
                near: 0.1,
                far: 100.0,
            },
            ambient_rgb: [0.1; 3],
            lights: vec![],
        }
    }
    fn scalar(axis: Axis3d, start: u64, end: u64, a: f64, b: f64, easing: Easing) -> AxisTrack3d {
        AxisTrack3d {
            axis,
            keyframes: vec![
                Keyframe {
                    frame: start,
                    value: a,
                    easing,
                },
                Keyframe {
                    frame: end,
                    value: b,
                    easing: Easing::Linear,
                },
            ],
        }
    }
    fn rotation(
        start: u64,
        end: u64,
        a: [f64; 4],
        b: [f64; 4],
        easing: Easing,
    ) -> Vec<QuaternionKeyframe3d> {
        vec![
            QuaternionKeyframe3d {
                frame: start,
                value_xyzw: a,
                easing,
            },
            QuaternionKeyframe3d {
                frame: end,
                value_xyzw: b,
                easing: Easing::Linear,
            },
        ]
    }
    fn evaluate(
        source: &Scene3d,
        sample: FrameSample,
        duration: u64,
    ) -> Result<EvaluatedSceneState3d<'_>, EvaluationError3d> {
        sample_scene3d(
            source,
            sample,
            duration,
            &SourceLimits3d::default(),
            "native",
        )
    }
    fn close(actual: [f64; 3], expected: [f64; 3]) {
        for (a, b) in actual.into_iter().zip(expected) {
            assert!((a - b).abs() < 2.0e-12, "{actual:?} != {expected:?}");
        }
    }
    fn z(rotation: Quat) -> [f64; 3] {
        rotation
            .rotate(Vec3::new([0.0, 0.0, 1.0]).unwrap())
            .unwrap()
            .to_array()
    }
    fn light() -> DirectionalLight3d {
        DirectionalLight3d {
            position_tracks: Vec::new(),
            emitter: None,
            id: "sun".into(),
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            rotation_keys: vec![],
            linear_rgb: [0.4, 0.5, 0.6],
            intensity: 1.0,
            intensity_keys: vec![],
            shadow: Shadow3d::None {},
        }
    }
    const ID: [f64; 4] = [0.0, 0.0, 0.0, 1.0];
    const HALF_TURN: [f64; 4] = [0.0, 1.0, 0.0, 0.0];

    #[test]
    fn tracked_focus_uses_axial_depth_and_rejects_invalid_target_samples() {
        let mut source = fixture();
        source.camera.focus_object = Some("object".into());
        source.camera.depth_of_field = Some(crate::scene3d::DepthOfField3d {
            aperture_radius: 0.1,
            focus_distance: 4.0,
            post_process: false,
        });
        // An off-axis object at x=100 and z=3 is 2 units along the camera's -Z axis.
        let state = evaluate(&source, FrameSample::integer(0), 20).unwrap();
        assert_eq!(state.effective_lens().unwrap().focus_distance, 2.0);
        source.objects[0].transform.translation[2] = 6.0;
        assert!(evaluate(&source, FrameSample::integer(0), 20).is_err());
        source.objects[0].transform.translation[2] = -200.0;
        assert!(evaluate(&source, FrameSample::integer(0), 20).is_err());
        source.camera.focus_object = Some("missing".into());
        assert!(evaluate(&source, FrameSample::integer(0), 20).is_err());
        source.camera.depth_of_field = None;
        source.camera.focus_object = Some("object".into());
        assert!(evaluate(&source, FrameSample::integer(0), 20).is_err());
    }

    #[test]
    fn trs_axes_replace_base_camera_and_borrow_payload() {
        let mut source = fixture();
        source.objects[0].animations.translation =
            vec![scalar(Axis3d::X, 0, 10, 0.0, 10.0, Easing::Linear)];
        source.objects[0].animations.scale =
            vec![scalar(Axis3d::Y, 0, 10, 2.0, 4.0, Easing::Linear)];
        source.camera.animations.translation =
            vec![scalar(Axis3d::Z, 0, 10, 5.0, 9.0, Easing::Linear)];
        source.camera.animations.rotation = rotation(0, 10, ID, HALF_TURN, Easing::Linear);
        let state = evaluate(&source, FrameSample::integer(5), 10).unwrap();
        assert_eq!(
            state.objects()[0].transform.pose.translation,
            [5.0, 2.0, 3.0]
        );
        assert_eq!(state.objects()[0].transform.scale, [1.0, 3.0, 1.0]);
        assert_eq!(state.camera().pose.translation, [0.0, 0.0, 7.0]);
        close(z(state.camera().pose.rotation), [1.0, 0.0, 0.0]);
        assert!(std::ptr::eq(state.source(), &source));
        assert_eq!(
            (
                state.objects()[0].mesh_index,
                state.objects()[0].material_index
            ),
            (0, 0)
        );
        assert_eq!(state.clear_rgba(), source.clear_rgba);
        assert_eq!(state.size(), [16, 16]);
        assert_eq!(state.admission().native_pixels, 256);
        assert!(state.owned_bytes() >= std::mem::size_of::<EvaluatedSceneState3d<'_>>());
    }

    #[test]
    fn quaternion_rational_halfturn_end_holds_and_nonmonotonic_queries() {
        let mut source = fixture();
        source.objects[0].animations.rotation = rotation(2, 4, ID, HALF_TURN, Easing::Linear);
        for (sample, angle) in [
            (FrameSample::integer(10), std::f64::consts::PI),
            (FrameSample::integer(0), 0.0),
            (FrameSample::integer(3), std::f64::consts::FRAC_PI_2),
            (
                FrameSample::new(2, 1, 4).unwrap(),
                std::f64::consts::FRAC_PI_8,
            ),
            (FrameSample::integer(3), std::f64::consts::FRAC_PI_2),
        ] {
            let state = evaluate(&source, sample, 10).unwrap();
            close(
                z(state.objects()[0].transform.pose.rotation),
                [angle.sin(), 0.0, angle.cos()],
            );
        }
        let start = evaluate(&source, FrameSample::integer(2), 10)
            .unwrap()
            .objects()[0]
            .transform
            .pose
            .rotation;
        let end = evaluate(&source, FrameSample::integer(4), 10)
            .unwrap()
            .objects()[0]
            .transform
            .pose
            .rotation;
        assert_eq!(start.to_array(), ID);
        assert_eq!(end.to_array(), HALF_TURN);
    }

    #[test]
    fn quaternion_antipodes_signed_zero_and_shortest_arc() {
        let mut source = fixture();
        source.objects[0].animations.rotation =
            rotation(0, 10, [-0.0, 0.0, -0.0, -1.0], ID, Easing::Linear);
        let q = evaluate(&source, FrameSample::integer(5), 10)
            .unwrap()
            .objects()[0]
            .transform
            .pose
            .rotation;
        assert_eq!(q.to_array().map(f64::to_bits), ID.map(f64::to_bits));
        let angle = 170.0_f64.to_radians() / 2.0;
        source.objects[0].animations.rotation = rotation(
            0,
            10,
            [0.0, angle.sin(), 0.0, angle.cos()],
            [0.0, -angle.sin(), 0.0, angle.cos()],
            Easing::Linear,
        );
        close(
            z(evaluate(&source, FrameSample::integer(5), 10)
                .unwrap()
                .objects()[0]
                .transform
                .pose
                .rotation),
            [0.0, 0.0, -1.0],
        );
    }

    #[test]
    fn quaternion_bounded_bezier_matches_shared_scalar_easing() {
        let mut source = fixture();
        // With x(t)=t and y(t)=3t²-2t³, progress 1/4 has exact authored weight 5/32.
        let easing = Easing::CubicBezier {
            x1: 1.0 / 3.0,
            y1: 0.0,
            x2: 2.0 / 3.0,
            y2: 1.0,
        };
        source.objects[0].animations.rotation = rotation(0, 2, ID, HALF_TURN, easing);
        source.objects[0].animations.translation = vec![scalar(Axis3d::X, 0, 2, 0.0, 1.0, easing)];
        let state = evaluate(&source, FrameSample::new(0, 1, 2).unwrap(), 2).unwrap();
        assert!((state.objects()[0].transform.pose.translation[0] - 5.0 / 32.0).abs() < 2.0e-12);
        let angle = std::f64::consts::PI * 5.0 / 32.0;
        close(
            z(state.objects()[0].transform.pose.rotation),
            [angle.sin(), 0.0, angle.cos()],
        );
    }

    #[test]
    fn exact_step_precedes_rounded_ratio_at_max_clock() {
        let mut source = fixture();
        source.objects[0].animations.rotation = rotation(0, u64::MAX, ID, HALF_TURN, Easing::Step);
        source.objects[0].animations.translation =
            vec![scalar(Axis3d::X, 0, u64::MAX, 2.0, 9.0, Easing::Step)];
        let before = FrameSample::new(u64::MAX - 1, u32::MAX - 1, u32::MAX).unwrap();
        let state = evaluate(&source, before, u64::MAX).unwrap();
        assert_eq!(state.objects()[0].transform.pose.rotation.to_array(), ID);
        assert_eq!(state.objects()[0].transform.pose.translation[0], 2.0);
        assert_eq!(
            evaluate(&source, FrameSample::integer(u64::MAX), u64::MAX)
                .unwrap()
                .objects()[0]
                .transform
                .pose
                .rotation
                .to_array(),
            HALF_TURN
        );
    }

    #[test]
    fn adjacent_huge_and_max_intervals_keep_relative_subframes() {
        for start in [(1_u64 << 53) + 17, u64::MAX - 2] {
            let mut source = fixture();
            source.objects[0].animations.rotation =
                rotation(start, start + 2, ID, HALF_TURN, Easing::Linear);
            source.objects[0].animations.translation = vec![scalar(
                Axis3d::X,
                start,
                start + 2,
                0.0,
                8.0,
                Easing::Linear,
            )];
            let middle = evaluate(&source, FrameSample::integer(start + 1), start + 2).unwrap();
            assert_eq!(middle.objects()[0].transform.pose.translation[0], 4.0);
            close(
                z(middle.objects()[0].transform.pose.rotation),
                [1.0, 0.0, 0.0],
            );
            let fraction =
                evaluate(&source, FrameSample::new(start, 1, 2).unwrap(), start + 2).unwrap();
            assert_eq!(fraction.objects()[0].transform.pose.translation[0], 2.0);
            close(
                z(fraction.objects()[0].transform.pose.rotation),
                [
                    std::f64::consts::FRAC_1_SQRT_2,
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                ],
            );
        }
    }

    #[test]
    fn light_and_shadow_share_canonical_rotation_and_origin_clock() {
        let mut source = fixture();
        let mut sun = light();
        sun.rotation_keys = rotation(0, 10, ID, HALF_TURN, Easing::Linear);
        sun.intensity_keys = scalar(Axis3d::X, 0, 10, 10.0, 14.0, Easing::Linear).keyframes;
        sun.shadow = Shadow3d::Orthographic {
            origin: [100.0, 20.0, 30.0],
            origin_translation_tracks: vec![scalar(Axis3d::X, 0, 10, 100.0, 104.0, Easing::Linear)],
            vertical_span: 20.0,
            near: 0.1,
            far: 100.0,
            resolution: 16,
            bias_ndc: 0.001,
            filter: ShadowFilter3d::Pcf3x3,
        };
        source.lights.push(sun);
        let state = evaluate(&source, FrameSample::integer(5), 10).unwrap();
        let sun = state.lights()[0];
        let shadow = sun.shadow.unwrap();
        assert_eq!(
            sun.rotation.to_array().map(f64::to_bits),
            shadow.rotation.to_array().map(f64::to_bits)
        );
        close(sun.direction, [1.0, 0.0, 0.0]);
        close(
            shadow
                .rotation
                .rotate(Vec3::new([0.0, 0.0, -1.0]).unwrap())
                .unwrap()
                .to_array(),
            [-1.0, 0.0, 0.0],
        );
        assert_eq!(shadow.origin, [102.0, 20.0, 30.0]);
        assert_eq!(sun.intensity, 12.0);
        assert_eq!(sun.linear_rgb, [0.4, 0.5, 0.6]);
        assert_eq!(shadow.filter, ShadowFilter3d::Pcf3x3);
    }

    #[test]
    fn punctual_position_is_world_space_and_intensity_still_uses_tracks() {
        let mut source = fixture();
        let mut spot = light();
        spot.emitter = Some(PunctualEmitter3d::Spot {
            position: [12.0, -4.0, 6.0],
            range: Some(20.0),
            inner_cone_radians: 0.2,
            outer_cone_radians: 0.7,
        });
        spot.rotation_keys = rotation(0, 10, ID, HALF_TURN, Easing::Linear);
        spot.intensity_keys = scalar(Axis3d::X, 0, 10, 10.0, 14.0, Easing::Linear).keyframes;
        source.lights.push(spot);
        let state = evaluate(&source, FrameSample::integer(5), 10).unwrap();
        let light = state.lights()[0];
        assert_eq!(light.emitter, source.lights[0].emitter);
        assert_eq!(light.intensity, 12.0);
        close(light.direction, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn point_and_spot_position_tracks_use_fractional_world_time() {
        for emitter in [
            PunctualEmitter3d::Point {
                position: [12.0, -4.0, 6.0],
                range: Some(20.0),
            },
            PunctualEmitter3d::Spot {
                position: [12.0, -4.0, 6.0],
                range: Some(20.0),
                inner_cone_radians: 0.2,
                outer_cone_radians: 0.7,
            },
        ] {
            let mut source = fixture();
            let mut moving = light();
            moving.emitter = Some(emitter);
            moving.position_tracks = vec![scalar(Axis3d::X, 0, 10, 2.0, 12.0, Easing::Linear)];
            source.lights.push(moving);
            let state = evaluate(&source, FrameSample::new(5, 1, 2).unwrap(), 10).unwrap();
            let position = match state.lights()[0].emitter.unwrap() {
                PunctualEmitter3d::Point { position, .. }
                | PunctualEmitter3d::Spot { position, .. } => position,
            };
            assert_eq!(position, [7.5, -4.0, 6.0]);
        }
    }

    #[test]
    fn position_track_easing_overshoot_is_checked_at_the_requested_sample() {
        let mut source = fixture();
        let mut moving = light();
        moving.emitter = Some(PunctualEmitter3d::Point {
            position: [0.0; 3],
            range: None,
        });
        moving.position_tracks = vec![scalar(
            Axis3d::X,
            0,
            10,
            0.0,
            1.0e12,
            Easing::CubicBezier {
                x1: 0.25,
                y1: 4.0,
                x2: 0.75,
                y2: 4.0,
            },
        )];
        source.lights.push(moving);
        let failure = evaluate(&source, FrameSample::integer(5), 10).unwrap_err();
        assert_eq!(failure.path, "native.lights[0].emitter.position");
        assert!(failure.message.contains("coordinate"));
    }

    #[test]
    fn zero_scale_is_a_sampled_path_error() {
        let mut source = fixture();
        source.objects[0].animations.scale =
            vec![scalar(Axis3d::Y, 0, 10, 1.0, -1.0, Easing::Linear)];
        let failure = evaluate(&source, FrameSample::integer(5), 10).unwrap_err();
        assert_eq!(failure.path, "native.objects[0].transform.scale[1]");
        assert_eq!(failure.sample, FrameSample::integer(5));
        assert!(failure.message.contains("nonzero"));
    }

    fn overshoot() -> Easing {
        Easing::Spring {
            mass: 1.0,
            stiffness: 100.0,
            damping: 0.0,
            initial_velocity: 0.0,
        }
    }
    #[test]
    fn spring_intensity_overshoot_is_rejected_without_clamping() {
        for (a, b) in [(0.0, 64.0), (64.0, 0.0)] {
            let mut source = fixture();
            let mut sun = light();
            sun.intensity_keys = scalar(Axis3d::X, 0, 100, a, b, overshoot()).keyframes;
            source.lights.push(sun);
            source
                .validate_source(100, &SourceLimits3d::default(), "native")
                .unwrap();
            let failure = evaluate(&source, FrameSample::integer(30), 100).unwrap_err();
            assert_eq!(failure.path, "native.lights[0].intensity");
            assert!(failure.message.contains("[0, 64]"));
        }
    }

    #[test]
    fn positive_spring_scale_knots_can_still_sample_to_zero() {
        let mut source = fixture();
        let weight = overshoot().evaluate(0.3);
        assert!(weight > 1.0);
        // a=w and b=w-1 make the existing scalar expression cancel exactly at this sample.
        source.objects[0].animations.scale =
            vec![scalar(Axis3d::Z, 0, 100, weight, weight - 1.0, overshoot())];
        source
            .validate_source(100, &SourceLimits3d::default(), "native")
            .unwrap();
        let failure = evaluate(&source, FrameSample::integer(30), 100).unwrap_err();
        assert_eq!(failure.path, "native.objects[0].transform.scale[2]");
        assert!(failure.message.contains("nonzero"));
    }

    #[test]
    fn scalar_spring_overflow_cannot_return_nonfinite_gpu_input() {
        let mut source = fixture();
        // Unequal endpoints force a genuinely unrepresentable spring overshoot;
        // equal endpoints are now preserved exactly by constant-track evaluation.
        source.objects[0].animations.translation =
            vec![scalar(Axis3d::X, 0, 100, 0.0, f64::MAX, overshoot())];
        source
            .validate_source(100, &SourceLimits3d::default(), "native")
            .unwrap();
        let failure = evaluate(&source, FrameSample::integer(30), 100).unwrap_err();
        assert_eq!(failure.path, "native.objects[0].transform.translation[0]");
        assert!(failure.message.contains("finite"));
    }

    #[test]
    fn complete_source_admission_precedes_evaluated_vectors() {
        let mut source = fixture();
        // This unused malformed source must win even though a used object's sampled scale is zero.
        source.meshes.push(Mesh3d {
            id: "unused".into(),
            source: MeshSource3d::Box {
                size: [f64::NAN, 1.0, 1.0],
            },
        });
        source.objects[0].animations.scale =
            vec![scalar(Axis3d::X, 0, 10, 1.0, -1.0, Easing::Linear)];
        let failure = evaluate(&source, FrameSample::integer(5), 10).unwrap_err();
        assert!(failure.path.starts_with("native.meshes[1]"), "{failure}");
    }
}
