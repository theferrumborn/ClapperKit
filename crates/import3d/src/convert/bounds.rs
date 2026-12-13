//! Bounded integer-frame world-space bounds for converted native 3D models.
use rve_render::scene3d::mesh::{MeshVertex3d, generate_animated_skinned_mesh};
use rve_render::scene3d::transform::ObjectTransform3d;
use rve_scene::FrameSample;
use rve_scene::scene3d::{
    Camera3d, MeshSource3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, SourceLimits3d,
    SpatialSamples3d,
};
use rve_scene::scene3d_eval::sample_scene3d;

use super::{Bounds3, ConvertedModel};

// Both validation and vertex transformation cost grow with imported source size per frame.
const MAX_SAMPLE_WORK: u64 = 20_000_000;
const MAX_GENERATED_MESH_BYTES: u64 = 64 * 1024 * 1024;

fn vertex_count(source: &MeshSource3d) -> Result<u64, String> {
    match source {
        MeshSource3d::Indexed { vertices, .. } | MeshSource3d::SkinnedIndexed { vertices, .. } => {
            Ok(vertices.len() as u64)
        }
        _ => Err("sampled bounds require imported indexed meshes".into()),
    }
}

fn sampled_work(model: &ConvertedModel, frames: u64) -> Result<u64, String> {
    if frames == 0 {
        return Err("sampled bounds require a positive frame count".into());
    }
    // Sampling validates the entire mesh table in addition to each object instance.
    let mut per_frame = model.meshes.iter().try_fold(0_u64, |total, mesh| {
        total
            .checked_add(vertex_count(&mesh.source)?)
            .ok_or_else(|| String::from("sampled bounds work overflow"))
    })?;
    for object in &model.objects {
        let mesh = model
            .meshes
            .iter()
            .find(|mesh| mesh.id == object.mesh)
            .ok_or("sampled bounds object references a missing mesh")?;
        per_frame = per_frame
            .checked_add(vertex_count(&mesh.source)?)
            .ok_or("sampled bounds work overflow")?;
        if let MeshSource3d::SkinnedIndexed { skin, .. } = &mesh.source {
            per_frame = per_frame
                .checked_add(skin.joints.len() as u64)
                .ok_or("sampled bounds work overflow")?;
        }
    }
    per_frame
        .checked_mul(frames)
        .ok_or_else(|| String::from("sampled bounds work overflow"))
}

fn outward(value: f64, lower: bool) -> Result<f32, String> {
    let rounded = value as f32;
    if !value.is_finite() || !rounded.is_finite() {
        return Err("sampled bounds exceed finite f32 coordinates".into());
    }
    // Existing Bounds3 stores f32, so widen rounding to avoid clipping a represented vertex.
    let result = if lower && f64::from(rounded) > value {
        rounded.next_down()
    } else if !lower && f64::from(rounded) < value {
        rounded.next_up()
    } else {
        rounded
    };
    if !result.is_finite() {
        return Err("sampled bounds exceed finite f32 coordinates".into());
    }
    Ok(result)
}

fn calculate(scene: &Scene3d, frames: u64, limits: &SourceLimits3d) -> Result<Bounds3, String> {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for frame in 0..frames {
        let sample = FrameSample::integer(frame);
        let state = sample_scene3d(scene, sample, frames, limits, "bounds")
            .map_err(|error| format!("native scene sampling failed: {error}"))?;
        for object in state.objects() {
            let source = &scene.meshes[object.mesh_index].source;
            // Identity camera makes view-space positions equal world positions.
            let transform = ObjectTransform3d::new(state.camera(), *object, None, [16, 16])
                .map_err(|error| format!("native world transform failed: {error}"))?;
            let mut observe = |vertex: MeshVertex3d| -> Result<(), String> {
                let position = transform
                    .transform_vertex(vertex)
                    .map_err(|error| format!("native vertex transform failed: {error}"))?
                    .view_position;
                for axis in 0..3 {
                    min[axis] = min[axis].min(position[axis]);
                    max[axis] = max[axis].max(position[axis]);
                }
                Ok(())
            };
            match source {
                MeshSource3d::Indexed { vertices, .. } => {
                    for vertex in vertices {
                        observe(MeshVertex3d {
                            position: vertex.position,
                            normal: vertex.normal,
                            color: vertex.color,
                        })?;
                    }
                }
                MeshSource3d::SkinnedIndexed { skin, .. } => {
                    let generated = generate_animated_skinned_mesh(
                        source,
                        skin,
                        sample,
                        frames,
                        limits,
                        MAX_GENERATED_MESH_BYTES,
                        "bounds.mesh",
                    )
                    .map_err(|error| format!("native skin evaluation failed: {error}"))?;
                    for &vertex in generated.vertices() {
                        observe(vertex)?;
                    }
                }
                _ => return Err("sampled bounds require imported indexed meshes".into()),
            }
        }
    }
    if min.iter().chain(max.iter()).any(|value| !value.is_finite()) {
        return Err("sampled bounds contain no finite vertices".into());
    }
    Ok(Bounds3 {
        min: [
            outward(min[0], true)?,
            outward(min[1], true)?,
            outward(min[2], true)?,
        ],
        max: [
            outward(max[0], false)?,
            outward(max[1], false)?,
            outward(max[2], false)?,
        ],
    })
}

/// Bound all sampled output frames without cloning retained model geometry.
pub(super) fn sampled_bounds(
    model: &mut ConvertedModel,
    frames: u64,
    limits: &SourceLimits3d,
) -> Result<Bounds3, String> {
    sampled_bounds_with_limit(model, frames, limits, MAX_SAMPLE_WORK)
}

fn sampled_bounds_with_limit(
    model: &mut ConvertedModel,
    frames: u64,
    limits: &SourceLimits3d,
    max_work: u64,
) -> Result<Bounds3, String> {
    let work = sampled_work(model, frames)?;
    if work > max_work {
        return Err(format!(
            "sampled bounds require {work} vertex/joint visits, above the {max_work} limit"
        ));
    }
    // Move source arrays temporarily and restore them even when any sampled frame fails.
    let mut scene = Scene3d {
        environment_asset: None,
        width: 16,
        height: 16,
        clear_rgba: [0.0; 4],
        samples: SpatialSamples3d::Center,
        meshes: std::mem::take(&mut model.meshes),
        materials: std::mem::take(&mut model.materials),
        objects: std::mem::take(&mut model.objects),
        camera: Camera3d {
            focus_object: None,
            depth_of_field: None,
            atmosphere: None,
            pose: Pose3d {
                translation: [0.0; 3],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
            animations: PoseAnimation3d {
                translation: Vec::new(),
                rotation: Vec::new(),
            },
            projection: Projection3d::Orthographic { vertical_span: 2.0 },
            near: 1.0,
            far: 2.0,
        },
        ambient_rgb: [0.0; 3],
        lights: Vec::new(),
    };
    let result = calculate(&scene, frames, limits);
    model.meshes = std::mem::take(&mut scene.meshes);
    model.materials = std::mem::take(&mut scene.materials);
    model.objects = std::mem::take(&mut scene.objects);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_scene::scene3d::{
        AlphaMode3d, Axis3d, AxisTrack3d, CullMode3d, Material3d, Mesh3d, Object3d, Transform3d,
        TransformAnimation3d, Vertex3d,
    };
    use rve_scene::scene3d_eval::AnimatedSkinJoint3d;
    use rve_scene::skin3d::{SkinBinding3d, SkinInfluence3d};

    fn transform() -> Transform3d {
        Transform3d {
            translation: [0.0; 3],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }
    }
    fn animation() -> TransformAnimation3d {
        TransformAnimation3d {
            translation: vec![AxisTrack3d {
                axis: Axis3d::X,
                keyframes: serde_json::from_value(serde_json::json!([
                    {"frame":0,"value":0.0,"easing":{"type":"linear"}},
                    {"frame":1,"value":3.0,"easing":{"type":"linear"}}
                ]))
                .unwrap(),
            }],
            scale: vec![],
            rotation: vec![],
        }
    }
    fn fixture(skinned: bool) -> ConvertedModel {
        let vertices: Vec<_> = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]
            .map(|position| Vertex3d {
                position,
                normal: [0., 0., 1.],
                color: [1.; 4],
            })
            .into();
        let triangles = vec![[0, 1, 2]];
        let source = if skinned {
            MeshSource3d::SkinnedIndexed {
                vertices,
                triangles,
                skin: SkinBinding3d {
                    joints: vec![AnimatedSkinJoint3d {
                        parent: None,
                        transform: transform(),
                        animations: animation(),
                        inverse_bind: [
                            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
                        ],
                    }],
                    influences: vec![
                        SkinInfluence3d {
                            joints: [0; 4],
                            weights: [1., 0., 0., 0.]
                        };
                        3
                    ],
                },
            }
        } else {
            MeshSource3d::Indexed {
                vertices,
                triangles,
            }
        };
        ConvertedModel {
            meshes: vec![Mesh3d {
                id: "mesh".into(),
                source,
            }],
            materials: vec![Material3d {
                pbr: None,
                id: "material".into(),
                base_rgba: [1.; 4],
                alpha: AlphaMode3d::Opaque {},
                diffuse: 1.,
                specular_rgb: [0.; 3],
                shininess: 8.,
                cull: CullMode3d::None,
            }],
            objects: vec![Object3d {
                id: "object".into(),
                mesh: "mesh".into(),
                material: "material".into(),
                transform: transform(),
                animations: if skinned {
                    TransformAnimation3d {
                        translation: vec![],
                        scale: vec![],
                        rotation: vec![],
                    }
                } else {
                    animation()
                },
                casts_shadow: false,
                receives_shadow: false,
            }],
            mesh_uvs: vec![],
            world_bounds: None,
            warnings: vec![],
        }
    }

    #[test]
    fn animated_rigid_and_skinned_geometry_expand_world_bounds() {
        for skinned in [false, true] {
            let mut model = fixture(skinned);
            let bounds = sampled_bounds(&mut model, 2, &SourceLimits3d::default()).unwrap();
            assert_eq!(bounds.min, [0., 0., 0.]);
            assert_eq!(bounds.max, [4., 1., 0.]);
            assert_eq!(
                (
                    model.meshes.len(),
                    model.materials.len(),
                    model.objects.len()
                ),
                (1, 1, 1)
            );
        }
    }

    #[test]
    fn over_budget_and_sampling_errors_restore_original_geometry() {
        let mut model = fixture(false);
        assert!(sampled_bounds_with_limit(&mut model, 2, &SourceLimits3d::default(), 1).is_err());
        assert_eq!(
            (
                model.meshes.len(),
                model.materials.len(),
                model.objects.len()
            ),
            (1, 1, 1)
        );
        model.objects[0].material = "missing".into();
        assert!(sampled_bounds(&mut model, 2, &SourceLimits3d::default()).is_err());
        assert_eq!(
            (
                model.meshes.len(),
                model.materials.len(),
                model.objects.len()
            ),
            (1, 1, 1)
        );
    }

    #[test]
    fn f32_rounding_is_outward() {
        let value = 1.0 + f64::from(f32::EPSILON) / 4.0;
        assert!(f64::from(outward(value, true).unwrap()) <= value);
        assert!(f64::from(outward(value, false).unwrap()) >= value);
        assert!(f64::from(outward(-value, true).unwrap()) <= -value);
        assert!(f64::from(outward(-value, false).unwrap()) >= -value);
    }
}
