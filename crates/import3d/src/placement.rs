//! Typed framing of converted model geometry, without scene JSON round trips.
use crate::{GltfConversion, fit};
use rve_scene::{
    Content,
    scene3d::{
        Camera3d, DirectionalLight3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, Shadow3d,
        SpatialSamples3d,
    },
    texture3d::TextureBindings3d,
};
use std::sync::Arc;

/// Move converted geometry into the shared legacy import camera/light preset.
///
/// `clear_rgba` is caller-selected encoded-sRGB straight RGBA, including alpha.
/// The surrounding scene background, duration, schema, layer identity and asset
/// publication remain caller-owned. PNG sidecars remain in `import.asset_files`.
/// Geometry and animation tracks move directly; no expanded model is serialized.
pub fn fitted_content(
    import: &mut GltfConversion,
    width: u32,
    height: u32,
    clear_rgba: [f32; 4],
) -> Result<Content, String> {
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return Err("model viewport dimensions must be in 1..=4096".into());
    }
    if clear_rgba
        .iter()
        .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
    {
        return Err("model clear RGBA must be finite and in 0..=1".into());
    }
    let bounds = import.model.world_bounds.ok_or("model has no bounds")?;
    // Preserve the verified yaw/elevation, vertical FOV and all-corner fit math.
    let (camera_rotation, toward_camera) = fit::aim(30.0, 25.0);
    let fitted = fit::perspective(bounds, width, height, 40.0, toward_camera)?;
    let (light_rotation, _) = fit::aim(55.0, 40.0);
    // An explicit authored rig replaces the default light and ambient preset together.
    let (ambient_rgb, lights) = match import.scene_lights.take() {
        Some(lights) => ([0.0; 3], lights),
        None => (
            [0.25; 3],
            vec![DirectionalLight3d {
                id: "key".into(),
                rotation_xyzw: light_rotation,
                rotation_keys: Vec::new(),
                position_tracks: Vec::new(),
                linear_rgb: [1.0; 3],
                intensity: 0.9,
                intensity_keys: Vec::new(),
                shadow: Shadow3d::None {},
                emitter: None,
            }],
        ),
    };
    let native = Arc::new(Scene3d {
        environment_asset: None,
        width,
        height,
        clear_rgba,
        samples: SpatialSamples3d::Fixed4,
        meshes: std::mem::take(&mut import.model.meshes),
        materials: std::mem::take(&mut import.model.materials),
        objects: std::mem::take(&mut import.model.objects),
        camera: Camera3d {
            focus_object: None,
            depth_of_field: None,
            atmosphere: None,
            pose: Pose3d {
                translation: fitted.eye,
                rotation_xyzw: camera_rotation,
            },
            animations: PoseAnimation3d {
                translation: Vec::new(),
                rotation: Vec::new(),
            },
            projection: Projection3d::Perspective {
                vertical_fov_degrees: 40.0,
            },
            near: fitted.near,
            far: fitted.far,
        },
        ambient_rgb,
        lights,
    });
    if import.texture_materials.is_empty()
        && import.texture_metallic_roughness.is_empty()
        && import.texture_emissive.is_empty()
        && import.texture_normal_maps.is_empty()
    {
        Ok(Content::Scene3d { scene: native })
    } else {
        // UVs and binding IDs stay paired; encoded PNG bytes remain for explicit publication.
        Ok(Content::Scene3dTextured {
            scene: native,
            textures: Arc::new(TextureBindings3d {
                mesh_uvs: std::mem::take(&mut import.model.mesh_uvs),
                materials: std::mem::take(&mut import.texture_materials),
                metallic_roughness: std::mem::take(&mut import.texture_metallic_roughness),
                emissive: std::mem::take(&mut import.texture_emissive),
                normal_maps: std::mem::take(&mut import.texture_normal_maps),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bounds3, ConvertedModel, ImportedImage};
    use rve_scene::{
        scene3d::{Mesh3d, MeshSource3d},
        texture3d::{MaterialTextureBinding3d, MeshUvBinding3d},
    };

    fn conversion() -> GltfConversion {
        GltfConversion {
            scene_lights: None,
            model: ConvertedModel {
                meshes: vec![Mesh3d {
                    id: "mesh".into(),
                    source: MeshSource3d::Box { size: [1.0; 3] },
                }],
                materials: Vec::new(),
                objects: Vec::new(),
                mesh_uvs: Vec::new(),
                world_bounds: Some(Bounds3 {
                    min: [-0.5; 3],
                    max: [0.5; 3],
                }),
                warnings: Vec::new(),
            },
            asset_files: Vec::new(),
            texture_materials: Vec::new(),
            texture_metallic_roughness: Vec::new(),
            texture_emissive: Vec::new(),
            texture_normal_maps: Vec::new(),
            animation: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn preset_moves_mesh_storage_and_preserves_caller_clear_alpha() {
        let mut import = conversion();
        let original = import.model.meshes.as_ptr();
        let content = fitted_content(&mut import, 640, 360, [0.16, 0.17, 0.19, 0.0]).unwrap();
        let Content::Scene3d { scene } = content else {
            panic!("plain content expected")
        };
        assert_eq!(scene.meshes.as_ptr(), original);
        assert!(import.model.meshes.is_empty());
        assert_eq!(scene.clear_rgba, [0.16, 0.17, 0.19, 0.0]);
        assert_eq!(scene.samples, SpatialSamples3d::Fixed4);
        assert_eq!(scene.ambient_rgb, [0.25; 3]);
        assert_eq!(scene.lights[0].intensity, 0.9);
        assert_eq!(scene.lights[0].rotation_xyzw, fit::aim(55.0, 40.0).0);
        assert_eq!(scene.camera.pose.rotation_xyzw, fit::aim(30.0, 25.0).0);
        assert!(scene.environment_asset.is_none() && scene.camera.depth_of_field.is_none());
    }

    #[test]
    fn textured_content_keeps_uvs_bindings_and_sidecar_ownership() {
        let mut import = conversion();
        import.model.mesh_uvs.push(MeshUvBinding3d {
            mesh: "mesh".into(),
            uv: vec![[0.0, 0.0]],
            tangents: Vec::new(),
        });
        import.texture_materials.push(MaterialTextureBinding3d {
            material: "surface".into(),
            asset: "png".into(),
        });
        import.asset_files.push(ImportedImage {
            id: "png".into(),
            png: vec![1, 2, 3],
        });
        let sidecar = import.asset_files[0].png.as_ptr();
        let content = fitted_content(&mut import, 360, 640, [0.0; 4]).unwrap();
        let Content::Scene3dTextured { textures, .. } = content else {
            panic!("texture content expected")
        };
        assert_eq!(textures.mesh_uvs[0].mesh, "mesh");
        assert_eq!(textures.materials[0].asset, "png");
        assert_eq!(import.asset_files[0].png.as_ptr(), sidecar);
        assert!(import.texture_materials.is_empty() && import.model.mesh_uvs.is_empty());
    }

    #[test]
    fn failed_fit_does_not_consume_conversion() {
        let mut import = conversion();
        let original = import.model.meshes.as_ptr();
        assert!(fitted_content(&mut import, 0, 360, [0.0; 4]).is_err());
        assert!(fitted_content(&mut import, 640, 360, [f32::NAN; 4]).is_err());
        import.model.world_bounds = None;
        assert!(fitted_content(&mut import, 640, 360, [0.0; 4]).is_err());
        assert_eq!(import.model.meshes.as_ptr(), original);
        assert_eq!(import.model.meshes.len(), 1);
    }

    #[test]
    fn typed_preset_matches_previous_empty_json_wrapper() {
        let mut import = conversion();
        let bounds = import.model.world_bounds.unwrap();
        let (rotation, direction) = fit::aim(30.0, 25.0);
        let fitted = fit::perspective(bounds, 640, 360, 40.0, direction).unwrap();
        let (light_rotation, _) = fit::aim(55.0, 40.0);
        // This is the previous wrapper's wire path, with no expanded geometry serialized.
        let wrapper = serde_json::json!({"schema_version":rve_scene::SCHEMA_VERSION,
            "name":"old","width":640,"height":360,"fps":{"numerator":30,"denominator":1},
            "duration_frames":1,"background":[0.16,0.17,0.19,1],"fonts":[],
            "layers":[{"id":"model","color":[1,1,1,1],"content":{"type":"scene3d","scene":{
                "width":640,"height":360,"clear_rgba":[0.16,0.17,0.19,1],"samples":"fixed4",
                "meshes":[],"materials":[],"objects":[],"camera":{
                    "pose":{"translation":fitted.eye,"rotation_xyzw":rotation},
                    "animations":{"translation":[],"rotation":[]},
                    "projection":{"type":"perspective","vertical_fov_degrees":40.0},
                    "near":fitted.near,"far":fitted.far},
                "ambient_rgb":[0.25,0.25,0.25],"lights":[{"id":"key","rotation_xyzw":light_rotation,
                    "rotation_keys":[],"linear_rgb":[1,1,1],"intensity":0.9,"intensity_keys":[],
                    "shadow":{"type":"none"}}]}}}]});
        let legacy = rve_scene::parse_scene_bytes(&serde_json::to_vec(&wrapper).unwrap()).unwrap();
        let Content::Scene3d { scene: old } = &legacy.layers[0].content else {
            panic!("native wrapper expected")
        };
        let Content::Scene3d { scene: new } =
            fitted_content(&mut import, 640, 360, [0.16, 0.17, 0.19, 1.0]).unwrap()
        else {
            panic!("native content expected")
        };
        assert_eq!(new.camera, old.camera);
        assert_eq!(new.lights, old.lights);
        assert_eq!(new.clear_rgba, old.clear_rgba);
        assert_eq!(new.ambient_rgb, old.ambient_rgb);
        assert_eq!(new.samples, old.samples);
    }
}
