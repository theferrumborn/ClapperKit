//! Exercise the shared native-model provider through ordinary renderer entry points.
use rve_render::{
    Backend, NativeModelProvider, RenderError, Renderer, RendererInputs, ResolvedNativeModel,
};
use rve_scene::{Asset, AssetKind, Content, FrameRate, Scene, scene3d::Scene3dAsset};
use std::sync::Arc;

struct TestProvider {
    scene: Arc<rve_scene::scene3d::Scene3d>,
    source: blake3::Hash,
    identity: blake3::Hash,
    animation_frames: Option<u64>,
}

impl NativeModelProvider for TestProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }
    fn source_digest(&self) -> blake3::Hash {
        self.source
    }
    fn resolve(
        &self,
        model: &Scene3dAsset,
        _fps: FrameRate,
    ) -> Result<Arc<rve_scene::scene3d::Scene3d>, RenderError> {
        if model.width != self.scene.width || model.height != self.scene.height {
            return Err(RenderError::InputSnapshot(
                "unexpected model dimensions".into(),
            ));
        }
        Ok(Arc::clone(&self.scene))
    }

    fn resolve_native(
        &self,
        model: &Scene3dAsset,
        fps: FrameRate,
    ) -> Result<ResolvedNativeModel, RenderError> {
        // The source clip duration is independent of its last animated key.
        Ok(ResolvedNativeModel {
            scene: self.resolve(model, fps)?,
            textures: None,
            animation_frames: self.animation_frames,
        })
    }
}

fn fixture() -> (
    Scene,
    Scene,
    RendererInputs,
    Arc<rve_scene::scene3d::Scene3d>,
) {
    let mut value: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    value["schema_version"] = serde_json::json!(35);
    value["width"] = serde_json::json!(64);
    value["height"] = serde_json::json!(36);
    value["layers"][0]["content"]["scene"]["width"] = serde_json::json!(64);
    value["layers"][0]["content"]["scene"]["height"] = serde_json::json!(36);
    // The linked provider accepts static geometry, while its host layer can animate.
    value["layers"][0]["animations"] = serde_json::json!([{
        "property": "opacity",
        "keyframes": [{"frame": 0, "value": 0.5}, {"frame": 10, "value": 1.0}]
    }]);
    let mut embedded = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
    let Content::Scene3d { scene } = &mut embedded.layers[0].content else {
        panic!("native fixture")
    };
    let animated_native = Arc::clone(scene);
    for object in &mut Arc::make_mut(scene).objects {
        object.animations.translation.clear();
        object.animations.scale.clear();
        object.animations.rotation.clear();
    }
    let native = Arc::clone(scene);
    let model = Scene3dAsset {
        asset: "model".into(),
        width: 64,
        height: 36,
        clear_rgba: native.clear_rgba,
        pbr: false,
        scene_lights: false,
        animation: None,
    };
    embedded.assets.push(Asset {
        id: "model".into(),
        path: "model.glb".into(),
        kind: AssetKind::Glb,
    });
    let mut referenced = embedded.clone();
    referenced.layers[0].content = Content::Scene3dAsset(model);
    let source: Arc<[u8]> = Arc::from(&b"captured glb bytes"[..]);
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("model".into(), Arc::clone(&source));
    inputs.model_providers.insert(
        "model".into(),
        Arc::new(TestProvider {
            scene: native,
            source: blake3::hash(&source),
            identity: blake3::hash(b"native model test identity"),
            animation_frames: None,
        }),
    );
    (embedded, referenced, inputs, animated_native)
}

#[test]
fn referenced_geometry_matches_embedded_and_binds_source() {
    let (embedded, referenced, inputs, _) = fixture();
    let mut original = Renderer::new_with_inputs(&embedded, inputs.clone(), Backend::Cpu).unwrap();
    let mut loaded = Renderer::new_with_inputs(&referenced, inputs.clone(), Backend::Cpu).unwrap();
    for frame in [0, 5, 10] {
        assert_eq!(
            original.render(&embedded, frame).unwrap().rgba,
            loaded.render(&referenced, frame).unwrap().rgba
        );
    }
    assert_ne!(
        original.render(&embedded, 0).unwrap().rgba,
        original.render(&embedded, 10).unwrap().rgba
    );
    let mut missing = inputs.clone();
    missing.model_providers.clear();
    let mut missing = Renderer::new_with_inputs(&referenced, missing, Backend::Cpu).unwrap();
    assert!(missing.render(&referenced, 0).is_err());
    let mut stale = inputs;
    stale
        .asset_bytes
        .insert("model".into(), Arc::from(&b"changed source"[..]));
    assert!(Renderer::new_with_inputs(&referenced, stale, Backend::Cpu).is_err());
}

#[test]
fn converter_identity_is_part_of_both_input_fingerprints() {
    let (_, _, inputs, _) = fixture();
    let mut changed = inputs.clone();
    let native = changed.model_providers["model"]
        .resolve(
            &Scene3dAsset {
                asset: "model".into(),
                width: 64,
                height: 36,
                clear_rgba: [0.0; 4],
                pbr: false,
                scene_lights: false,
                animation: None,
            },
            FrameRate {
                numerator: 30,
                denominator: 1,
            },
        )
        .unwrap();
    let source = blake3::hash(&changed.asset_bytes["model"]);
    changed.model_providers.insert(
        "model".into(),
        Arc::new(TestProvider {
            scene: native,
            source,
            identity: blake3::hash(b"another conversion"),
            animation_frames: None,
        }),
    );
    assert_ne!(inputs.fingerprint(), changed.fingerprint());
    assert_ne!(inputs.binding_fingerprint(), changed.binding_fingerprint());
}

#[test]
fn referenced_geometry_as_mask_matches_embedded() {
    let (mut embedded, mut referenced, inputs, _) = fixture();
    // The same model is also visited through the layer's independent mask path.
    embedded.layers[0].mask = Some(rve_scene::Mask {
        content: embedded.layers[0].content.clone(),
        transform: Default::default(),
        animations: Vec::new(),
        invert: false,
    });
    referenced.layers[0].mask = Some(rve_scene::Mask {
        content: referenced.layers[0].content.clone(),
        transform: Default::default(),
        animations: Vec::new(),
        invert: false,
    });
    let mut original = Renderer::new_with_inputs(&embedded, inputs.clone(), Backend::Cpu).unwrap();
    let mut loaded = Renderer::new_with_inputs(&referenced, inputs, Backend::Cpu).unwrap();
    assert_eq!(
        original.render(&embedded, 0).unwrap().rgba,
        loaded.render(&referenced, 0).unwrap().rgba
    );
}

#[test]
fn referenced_geometry_inside_composition_matches_embedded() {
    let (mut embedded, mut referenced, inputs, _) = fixture();
    for scene in [&mut embedded, &mut referenced] {
        let child = scene.layers[0].clone();
        scene.compositions.push(rve_scene::Composition {
            id: "child".into(),
            width: scene.width,
            height: scene.height,
            duration_frames: scene.duration_frames,
            seed: 0,
            background: [0.0; 4],
            font_scope: None,
            layers: vec![child],
            camera: None,
            rig: None,
            pixel_canvas: None,
        });
        scene.layers[0].content = Content::Composition {
            composition: "child".into(),
        };
    }
    let mut original = Renderer::new_with_inputs(&embedded, inputs.clone(), Backend::Cpu).unwrap();
    let mut loaded = Renderer::new_with_inputs(&referenced, inputs, Backend::Cpu).unwrap();
    assert_eq!(
        original.render(&embedded, 0).unwrap().rgba,
        loaded.render(&referenced, 0).unwrap().rgba
    );
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[test]
fn referenced_geometry_matches_embedded_on_metal() {
    let (embedded, referenced, inputs, _) = fixture();
    let mut original = Renderer::new_with_inputs(&embedded, inputs.clone(), Backend::Gpu).unwrap();
    let mut loaded = Renderer::new_with_inputs(&referenced, inputs, Backend::Gpu).unwrap();
    for frame in [0, 5, 10] {
        assert_eq!(
            original.render(&embedded, frame).unwrap().rgba,
            loaded.render(&referenced, frame).unwrap().rgba
        );
    }
}

#[test]
fn captured_model_rejects_provider_with_animated_geometry() {
    let (_, referenced, mut inputs, animated_native) = fixture();
    let source = blake3::hash(&inputs.asset_bytes["model"]);
    inputs.model_providers.insert(
        "model".into(),
        Arc::new(TestProvider {
            scene: animated_native,
            source,
            identity: blake3::hash(b"animated native model test identity"),
            animation_frames: None,
        }),
    );
    let error = Renderer::new_with_inputs(&referenced, inputs, Backend::Cpu)
        .err()
        .expect("animated geometry must not resolve as a static captured model");
    assert!(
        error
            .to_string()
            .contains("captured model resolution must not contain animation keys")
    );
}

fn animated_fixture() -> (Scene, Scene, RendererInputs) {
    let (mut embedded, mut referenced, mut inputs, animated_native) = fixture();
    embedded.layers[0].content = Content::Scene3d {
        scene: Arc::clone(&animated_native),
    };
    let Content::Scene3dAsset(model) = &mut referenced.layers[0].content else {
        panic!("expected compact model")
    };
    model.animation = Some(0);
    let source = blake3::hash(&inputs.asset_bytes["model"]);
    inputs.model_providers.insert(
        "model".into(),
        Arc::new(TestProvider {
            scene: animated_native,
            source,
            identity: blake3::hash(b"animated native model test identity"),
            animation_frames: Some(embedded.duration_frames),
        }),
    );
    (embedded, referenced, inputs)
}

fn animated_reference_matches_embedded(backend: Backend) {
    let (embedded, referenced, inputs) = animated_fixture();
    let mut original = Renderer::new_with_inputs(&embedded, inputs.clone(), backend).unwrap();
    let mut linked = Renderer::new_with_inputs(&referenced, inputs, backend).unwrap();
    let mut seen = Vec::new();
    // Non-monotonic seeks exercise cached frame identity as well as first and final poses.
    for frame in [0, 150, 299, 0, 299] {
        let pixels = original.render(&embedded, frame).unwrap().rgba;
        assert_eq!(pixels, linked.render(&referenced, frame).unwrap().rgba);
        seen.push(pixels);
    }
    assert_ne!(seen[0], seen[1]);
    assert_eq!(seen[0], seen[3]);
    assert_eq!(seen[2], seen[4]);
}

#[test]
fn animated_reference_matches_embedded_on_cpu() {
    animated_reference_matches_embedded(Backend::Cpu);
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[test]
fn animated_reference_matches_embedded_on_metal() {
    animated_reference_matches_embedded(Backend::Gpu);
}

#[test]
fn animated_reference_uses_mask_and_composition_clocks() {
    let (mut embedded, mut referenced, inputs) = animated_fixture();
    for scene in [&mut embedded, &mut referenced] {
        // The mask has its own owner clock inside a composition whose layer starts later.
        let model = scene.layers[0].content.clone();
        scene.layers[0].mask = Some(rve_scene::Mask {
            content: model,
            transform: Default::default(),
            animations: Vec::new(),
            invert: false,
        });
        let child = scene.layers[0].clone();
        scene.compositions.push(rve_scene::Composition {
            id: "animated-child".into(),
            width: scene.width,
            height: scene.height,
            duration_frames: scene.duration_frames,
            seed: 0,
            background: [0.0; 4],
            font_scope: None,
            layers: vec![child],
            camera: None,
            rig: None,
            pixel_canvas: None,
        });
        scene.layers[0].content = Content::Composition {
            composition: "animated-child".into(),
        };
        scene.layers[0].mask = None;
        scene.layers[0].start_frame = 10;
    }
    let mut original = Renderer::new_with_inputs(&embedded, inputs.clone(), Backend::Cpu).unwrap();
    let mut linked = Renderer::new_with_inputs(&referenced, inputs, Backend::Cpu).unwrap();
    for frame in [10, 85, 160] {
        assert_eq!(
            original.render(&embedded, frame).unwrap().rgba,
            linked.render(&referenced, frame).unwrap().rgba
        );
    }
}
