//! Checked retained-source capacity accounting, independent of source validity or rendering.
use crate::scene3d::{AxisTrack3d, MeshSource3d, Scene3d, Shadow3d, SourceError3d};

fn memory_error(path: &str, field: &'static str) -> SourceError3d {
    SourceError3d {
        path: format!("{path}.{field}"),
        message: "retained 3D source byte count overflow".into(),
    }
}

fn add_bytes(
    total: u64,
    amount: u64,
    path: &str,
    field: &'static str,
) -> Result<u64, SourceError3d> {
    total
        .checked_add(amount)
        .ok_or_else(|| memory_error(path, field))
}

fn array_bytes(
    count: usize,
    stride: usize,
    path: &str,
    field: &'static str,
) -> Result<u64, SourceError3d> {
    let count = u64::try_from(count).map_err(|_| memory_error(path, field))?;
    let stride = u64::try_from(stride).map_err(|_| memory_error(path, field))?;
    count
        .checked_mul(stride)
        .ok_or_else(|| memory_error(path, field))
}

fn vector_bytes<T>(values: &Vec<T>, path: &str, field: &'static str) -> Result<u64, SourceError3d> {
    // Capacity, including unused slots, is retained ownership; inline Vec headers are counted by owners.
    array_bytes(values.capacity(), size_of::<T>(), path, field)
}

fn string_bytes(value: &String, path: &str, field: &'static str) -> Result<u64, SourceError3d> {
    array_bytes(value.capacity(), 1, path, field)
}

fn axes_bytes(
    tracks: &Vec<AxisTrack3d>,
    path: &str,
    field: &'static str,
) -> Result<u64, SourceError3d> {
    let mut bytes = vector_bytes(tracks, path, field)?;
    for track in tracks {
        bytes = add_bytes(
            bytes,
            vector_bytes(&track.keyframes, path, field)?,
            path,
            field,
        )?;
    }
    Ok(bytes)
}

/// Owner header plus all nested Vec/String capacities. No source validation or allocation occurs on success.
/// Arc control blocks, allocator metadata, caller references and generated/prepared geometry are excluded.
pub fn source_owned_bytes(scene: &Scene3d, path: &str) -> Result<u64, SourceError3d> {
    let mut bytes = array_bytes(1, size_of::<Scene3d>(), path, "$owner")?;
    if let Some(id) = &scene.environment_asset {
        bytes = add_bytes(bytes, id.capacity() as u64, path, "environment_asset")?;
    }
    for amount in [
        vector_bytes(&scene.lights, path, "lights")?,
        axes_bytes(
            &scene.camera.animations.translation,
            path,
            "camera.animations.translation",
        )?,
        vector_bytes(
            &scene.camera.animations.rotation,
            path,
            "camera.animations.rotation",
        )?,
    ] {
        bytes = add_bytes(bytes, amount, path, "$source")?;
    }
    if let Some(id) = &scene.camera.focus_object {
        bytes = add_bytes(
            bytes,
            string_bytes(id, path, "camera.focus_object")?,
            path,
            "$source",
        )?;
    }
    bytes = add_bytes(
        bytes,
        model_parts_heap_bytes(&scene.meshes, &scene.materials, &scene.objects, path)?,
        path,
        "$source",
    )?;
    for light in &scene.lights {
        for amount in [
            string_bytes(&light.id, path, "lights.id")?,
            vector_bytes(&light.rotation_keys, path, "lights.rotation_keys")?,
            vector_bytes(&light.intensity_keys, path, "lights.intensity_keys")?,
            axes_bytes(&light.position_tracks, path, "lights.position_tracks")?,
        ] {
            bytes = add_bytes(bytes, amount, path, "lights")?;
        }
        if let Shadow3d::Orthographic {
            origin_translation_tracks,
            ..
        } = &light.shadow
        {
            bytes = add_bytes(
                bytes,
                axes_bytes(
                    origin_translation_tracks,
                    path,
                    "lights.shadow.origin_translation_tracks",
                )?,
                path,
                "lights.shadow",
            )?;
        }
    }
    // Easing, keyframes, transforms, lens/material values and enums contain no further heap owners.
    Ok(bytes)
}

/// Retained mesh/material/object vector capacities and their nested heap owners.
/// The containing owner's Vec headers and inline fields must be charged separately.
pub fn model_parts_heap_bytes(
    meshes: &Vec<crate::scene3d::Mesh3d>,
    materials: &Vec<crate::scene3d::Material3d>,
    objects: &Vec<crate::scene3d::Object3d>,
    path: &str,
) -> Result<u64, SourceError3d> {
    // Reuse the same field-specific arithmetic and error paths as full scene accounting.
    let mut bytes = 0;
    for amount in [
        vector_bytes(meshes, path, "meshes")?,
        vector_bytes(materials, path, "materials")?,
        vector_bytes(objects, path, "objects")?,
    ] {
        bytes = add_bytes(bytes, amount, path, "$source")?;
    }
    for mesh in meshes {
        bytes = add_bytes(
            bytes,
            string_bytes(&mesh.id, path, "meshes.id")?,
            path,
            "meshes",
        )?;
        if let MeshSource3d::Indexed {
            vertices,
            triangles,
        }
        | MeshSource3d::SkinnedIndexed {
            vertices,
            triangles,
            ..
        } = &mesh.source
        {
            bytes = add_bytes(
                bytes,
                vector_bytes(vertices, path, "meshes.source.vertices")?,
                path,
                "meshes",
            )?;
            bytes = add_bytes(
                bytes,
                vector_bytes(triangles, path, "meshes.source.triangles")?,
                path,
                "meshes",
            )?;
        }
        if let MeshSource3d::SkinnedIndexed { skin, .. } = &mesh.source {
            // The inline binding header is already included in the mesh vector capacity.
            bytes = add_bytes(
                bytes,
                crate::skin3d::skin_binding_heap_bytes(skin, path)?,
                path,
                "meshes.skin",
            )?;
        }
        // Procedural mesh alternatives have only inline numeric parameters, already in Mesh3d storage.
    }
    for material in materials {
        bytes = add_bytes(
            bytes,
            string_bytes(&material.id, path, "materials.id")?,
            path,
            "materials",
        )?;
    }
    for object in objects {
        for amount in [
            string_bytes(&object.id, path, "objects.id")?,
            string_bytes(&object.mesh, path, "objects.mesh")?,
            string_bytes(&object.material, path, "objects.material")?,
            axes_bytes(
                &object.animations.translation,
                path,
                "objects.animations.translation",
            )?,
            axes_bytes(&object.animations.scale, path, "objects.animations.scale")?,
            vector_bytes(
                &object.animations.rotation,
                path,
                "objects.animations.rotation",
            )?,
        ] {
            bytes = add_bytes(bytes, amount, path, "objects")?;
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::*;
    use rve_animation::{Easing, Keyframe};

    fn scene() -> Scene3d {
        Scene3d {
            environment_asset: None,
            width: 16,
            height: 8,
            clear_rgba: [0.0; 4],
            samples: SpatialSamples3d::Center,
            meshes: Vec::new(),
            materials: Vec::new(),
            objects: Vec::new(),
            lights: Vec::new(),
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
                projection: Projection3d::Perspective {
                    vertical_fov_degrees: 60.0,
                },
                near: 0.1,
                far: 100.0,
            },
            ambient_rgb: [0.1; 3],
        }
    }
    fn bytes(scene: &Scene3d) -> u64 {
        source_owned_bytes(scene, "native").unwrap()
    }
    fn named(capacity: usize) -> String {
        let mut value = String::with_capacity(capacity);
        value.push('x');
        value
    }
    fn object() -> Object3d {
        Object3d {
            id: String::new(),
            mesh: String::new(),
            material: String::new(),
            transform: Transform3d {
                translation: [0.0; 3],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
            },
            animations: TransformAnimation3d {
                translation: Vec::new(),
                scale: Vec::new(),
                rotation: Vec::new(),
            },
            casts_shadow: false,
            receives_shadow: false,
        }
    }
    fn light() -> DirectionalLight3d {
        DirectionalLight3d {
            position_tracks: Vec::new(),
            emitter: None,
            id: String::new(),
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            rotation_keys: Vec::new(),
            linear_rgb: [1.0; 3],
            intensity: 1.0,
            intensity_keys: Vec::new(),
            shadow: Shadow3d::None {},
        }
    }
    fn track(capacity: usize) -> AxisTrack3d {
        AxisTrack3d {
            axis: Axis3d::X,
            keyframes: Vec::with_capacity(capacity),
        }
    }

    #[test]
    fn empty_source_counts_one_owner_and_no_duplicate_inline_headers() {
        assert_eq!(bytes(&scene()), size_of::<Scene3d>() as u64);
    }

    #[test]
    fn unused_outer_capacity_counts_without_live_elements() {
        let mut source = scene();
        source.meshes = Vec::with_capacity(7);
        source.materials = Vec::with_capacity(5);
        source.objects = Vec::with_capacity(3);
        source.lights = Vec::with_capacity(2);
        let expected = size_of::<Scene3d>()
            + source.meshes.capacity() * size_of::<Mesh3d>()
            + source.materials.capacity() * size_of::<Material3d>()
            + source.objects.capacity() * size_of::<Object3d>()
            + source.lights.capacity() * size_of::<DirectionalLight3d>();
        assert_eq!(bytes(&source), expected as u64);
        assert!(source.meshes.is_empty() && source.objects.is_empty());
    }

    #[test]
    fn indexed_payloads_charge_capacity_not_length_and_procedural_payload_is_inline() {
        let mut source = scene();
        source.meshes.push(Mesh3d {
            id: String::new(),
            source: MeshSource3d::Box { size: [1.0; 3] },
        });
        let before = bytes(&source);
        let vertices = Vec::<Vertex3d>::with_capacity(11);
        let triangles = Vec::<[u32; 3]>::with_capacity(17);
        let expected = vertices.capacity() * size_of::<Vertex3d>()
            + triangles.capacity() * size_of::<[u32; 3]>();
        source.meshes[0].source = MeshSource3d::Indexed {
            vertices,
            triangles,
        };
        assert_eq!(bytes(&source) - before, expected as u64);
        let before = bytes(&source);
        source.meshes[0].id = named(37);
        assert_eq!(
            bytes(&source) - before,
            source.meshes[0].id.capacity() as u64
        );
    }

    #[test]
    fn all_material_and_object_strings_charge_their_retained_buffers() {
        let mut source = scene();
        source.objects.push(object());
        source.materials.push(Material3d {
            pbr: None,
            id: String::new(),
            base_rgba: [1.0; 4],
            alpha: AlphaMode3d::Opaque {},
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 1.0,
            cull: CullMode3d::Back,
        });
        let before = bytes(&source);
        source.objects[0].id = named(19);
        source.objects[0].mesh = named(23);
        source.objects[0].material = named(29);
        source.materials[0].id = named(31);
        let expected = source.objects[0].id.capacity()
            + source.objects[0].mesh.capacity()
            + source.objects[0].material.capacity()
            + source.materials[0].id.capacity();
        assert_eq!(bytes(&source) - before, expected as u64);
    }

    #[test]
    fn camera_and_object_track_allocations_include_empty_reserved_key_storage() {
        let mut source = scene();
        source.objects.push(object());
        let before = bytes(&source);
        source.camera.animations.translation.push(track(13));
        source.camera.animations.rotation = Vec::with_capacity(7);
        source.objects[0].animations.translation.push(track(17));
        source.objects[0].animations.scale.push(track(19));
        source.objects[0].animations.rotation = Vec::with_capacity(11);
        let camera = &source.camera.animations;
        let object = &source.objects[0].animations;
        let outer_tracks =
            camera.translation.capacity() + object.translation.capacity() + object.scale.capacity();
        let keys = camera.translation[0].keyframes.capacity()
            + object.translation[0].keyframes.capacity()
            + object.scale[0].keyframes.capacity();
        let rotations = camera.rotation.capacity() + object.rotation.capacity();
        let expected = outer_tracks * size_of::<AxisTrack3d>()
            + keys * size_of::<Keyframe>()
            + rotations * size_of::<QuaternionKeyframe3d>();
        assert_eq!(bytes(&source) - before, expected as u64);
        // Adding an element within reserved key storage changes semantic length but not ownership.
        let before = bytes(&source);
        source.camera.animations.translation[0]
            .keyframes
            .push(Keyframe {
                frame: 0,
                value: 1.0,
                easing: Easing::Linear,
            });
        assert_eq!(bytes(&source), before);
    }

    #[test]
    fn light_and_shadow_track_storage_is_counted_without_inline_shadow_double_charge() {
        let mut source = scene();
        source.lights.push(light());
        let before = bytes(&source);
        source.lights[0].id = named(41);
        source.lights[0].intensity_keys = Vec::with_capacity(11);
        source.lights[0].rotation_keys = Vec::with_capacity(13);
        source.lights[0].position_tracks = Vec::with_capacity(2);
        source.lights[0].position_tracks.push(track(19));
        let mut tracks = Vec::with_capacity(3);
        tracks.push(track(17));
        let shadow_bytes = tracks.capacity() * size_of::<AxisTrack3d>()
            + tracks[0].keyframes.capacity() * size_of::<Keyframe>();
        source.lights[0].shadow = Shadow3d::Orthographic {
            origin: [0.0; 3],
            origin_translation_tracks: tracks,
            vertical_span: 4.0,
            near: 0.1,
            far: 10.0,
            resolution: 16,
            bias_ndc: 0.0,
            filter: ShadowFilter3d::One,
        };
        let light = &source.lights[0];
        let expected = light.id.capacity()
            + light.intensity_keys.capacity() * size_of::<Keyframe>()
            + light.rotation_keys.capacity() * size_of::<QuaternionKeyframe3d>()
            + light.position_tracks.capacity() * size_of::<AxisTrack3d>()
            + light.position_tracks[0].keyframes.capacity() * size_of::<Keyframe>()
            + shadow_bytes;
        assert_eq!(bytes(&source) - before, expected as u64);
    }

    #[test]
    fn arithmetic_overflow_has_typed_source_path_without_constructing_large_allocations() {
        let failure = add_bytes(u64::MAX, 1, "native", "$owner").unwrap_err();
        assert_eq!(failure.path, "native.$owner");
        assert!(failure.message.contains("overflow"));
        // This helper test exercises multiplication overflow on supported 64-bit hosts.
        if usize::BITS >= 64 {
            assert!(array_bytes(usize::MAX, 2, "native", "meshes").is_err());
        }
        assert_eq!(array_bytes(0, usize::MAX, "native", "empty").unwrap(), 0);
    }
}
