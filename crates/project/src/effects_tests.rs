//! Effective effect clocks and installed trusted code define reusable pixel identities.
use super::*;
use rve_render::{Backend, RenderError, Renderer, kernels::KernelContext};
use serde_json::Value;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "effects-project-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn open(&self, value: &Value) -> Project {
        let path = self.0.join("scene.json");
        fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        Project::open(&path).unwrap()
    }
    fn cache(&self) -> FrameCache {
        FrameCache::new(&self.0, 1024 * 1024).unwrap()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn document() -> Value {
    json!({"schema_version":9,"name":"Original trusted effect cache study","width":32,"height":24,
        "fps":{"numerator":30,"denominator":1},"duration_frames":12,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"patch","content":{"type":"rect","width":24,"height":16},
            "color":[0.36,0.49,0.64,1],"transform":{"x":4,"y":4}}]})
}
fn render(project: &Project, frame: u64) -> Frame {
    Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
        .unwrap()
        .render(&project.scene, frame)
        .unwrap()
}

#[test]
fn held_grain_ticks_reuse_pixels_and_equivalent_clock_edits_reuse_keys() {
    let root = Root::new();
    let mut value = document();
    value["layers"][0]["effects"] =
        json!([{"type":"grain","amount":0.3,"seed":u64::MAX,"hold_frames":4}]);
    let project = root.open(&value);
    let cache = root.cache();
    assert_eq!(
        cache.key(&project, 0).unwrap(),
        cache.key(&project, 3).unwrap()
    );
    assert_eq!(render(&project, 0), render(&project, 3));
    assert_ne!(
        cache.key(&project, 3).unwrap(),
        cache.key(&project, 4).unwrap()
    );
    assert_ne!(render(&project, 3), render(&project, 4));
    value["layers"][0]["effects"][0]["hold_frames"] = json!(2);
    let edited = root.open(&value);
    // Both declarations produce the exact same effective tick 1 and the same seeded field.
    assert_eq!(
        cache.key(&project, 4).unwrap(),
        cache.key(&edited, 2).unwrap()
    );
    assert_eq!(render(&project, 4), render(&edited, 2));
}

#[test]
fn identity_effects_and_disabled_dither_do_not_create_clock_dependencies() {
    let root = Root::new();
    let mut value = document();
    let ordinary = root.open(&value);
    let cache = root.cache();
    value["output"] = json!({});
    value["layers"][0]["effects"] = json!([
        {"type":"grain","amount":0,"seed":17},
        {"type":"displacement","amplitude_px":[0,0],"cell_size_px":12,"seed":999},
        {"type":"bloom","threshold":0.5,"knee":0.2,"sigma":3,"intensity":0},
        {"type":"drop_shadow","offset":[20,10],"sigma":4,"color":[1,0,0,0]}]);
    let identity = root.open(&value);
    assert_eq!(
        cache.key(&ordinary, 0).unwrap(),
        cache.key(&identity, 11).unwrap()
    );
    assert_eq!(render(&ordinary, 0), render(&identity, 11));
    value["output"] = json!({"dither":{"type":"ordered_bayer8"}});
    let dithered = root.open(&value);
    assert_ne!(
        cache.key(&identity, 0).unwrap(),
        cache.key(&dithered, 0).unwrap()
    );
    assert_ne!(render(&identity, 0), render(&dithered, 0));
}

#[test]
fn liquid_keys_follow_canonical_geometry_and_future_keys_preserve_early_hits() {
    let root = Root::new();
    let mut value = document();
    value["layers"][0]["transform"] = json!({});
    value["layers"][0]["content"] = json!({"type":"liquid_field","field":{"smoothness":2,"soft_edge":1,
        "blobs":[{"center":[8,10],"radius":4,"animations":[{"property":"x","keyframes":[
            {"frame":0,"value":8},{"frame":5,"value":12},{"frame":11,"value":22}]}]}]}});
    let before = root.open(&value);
    let cache = root.cache();
    value["layers"][0]["content"]["field"]["blobs"][0]["animations"][0]["keyframes"][2]["value"] =
        json!(26);
    let after = root.open(&value);
    assert_eq!(
        cache.key(&before, 2).unwrap(),
        cache.key(&after, 2).unwrap()
    );
    assert_eq!(render(&before, 2), render(&after, 2));
    assert_ne!(
        cache.key(&before, 9).unwrap(),
        cache.key(&after, 9).unwrap()
    );
    assert_ne!(render(&before, 9), render(&after, 9));
}

#[test]
fn remapped_layer_effect_clock_differs_from_owner_clock() {
    let root = Root::new();
    let mut value = document();
    value["layers"][0]["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,
        "stagger_frames":0,"duration_frames":4,"iterations":3,"direction":"reverse"},"stagger_index":0}]});
    value["layers"][0]["effects"] =
        json!([{"type":"grain","amount":0.3,"clock":"layer","hold_frames":2}]);
    let local = root.open(&value);
    let cache = root.cache();
    // Repeated reverse local ticks are equal even though the owning visual clock keeps advancing.
    assert_eq!(cache.key(&local, 0).unwrap(), cache.key(&local, 4).unwrap());
    assert_eq!(render(&local, 0), render(&local, 4));
    value["layers"][0]["effects"][0]["clock"] = json!("owner");
    let owner = root.open(&value);
    assert_ne!(cache.key(&owner, 0).unwrap(), cache.key(&owner, 4).unwrap());
    assert_ne!(render(&owner, 0), render(&owner, 4));
}

fn identity_kernel(
    _: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    _: &[f32],
) -> Result<(), RenderError> {
    output.copy_from_slice(input);
    Ok(())
}
fn registry(version: &str) -> Arc<TrustedKernelRegistry> {
    let mut builder = TrustedKernelRegistry::builder();
    builder
        .register(
            rve_scene::KernelSpec {
                id: "identity-host-v1".into(),
                version: version.into(),
                cpu_version: version.into(),
                parameters: vec![],
                work_per_pixel: 1,
                time_dependent: false,
            },
            "fn kernel_pixel(index:u32,pixel:vec4<f32>)->vec4<f32>{return pixel;}".into(),
            identity_kernel,
        )
        .unwrap();
    builder.build()
}

#[test]
fn installed_kernel_code_changes_source_and_explicit_backend_frame_identity() {
    let root = Root::new();
    let mut value = document();
    value["layers"][0]["effects"] =
        json!([{"type":"kernel","kernel":"identity-host-v1","parameters":[],"seed":7}]);
    let path = root.0.join("scene.json");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(Project::open(&path).is_err());
    let first = Project::open_with_kernels(&path, registry("v1")).unwrap();
    let second = Project::open_with_kernels(&path, registry("v2")).unwrap();
    let cache = root.cache();
    assert_ne!(first.content_hash, second.content_hash);
    assert_ne!(
        cache.key_with_backend(&first, 0, "same-host").unwrap(),
        cache.key_with_backend(&second, 0, "same-host").unwrap()
    );
    assert_eq!(
        cache.key(&first, 0).unwrap(),
        cache.key(&first, 11).unwrap()
    );
    assert_eq!(render(&first, 0), render(&first, 11));
    value["layers"][0]["effects"][0]["seed"] = json!(8);
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let seeded = Project::open_with_kernels(&path, registry("v1")).unwrap();
    // Static descriptors omit clocks only; seeds remain available to trusted callbacks.
    assert_ne!(
        cache.key(&first, 0).unwrap(),
        cache.key(&seeded, 0).unwrap()
    );
}

#[test]
fn tape_kernel_cache_follows_held_owner_and_remapped_layer_clocks() {
    let root = Root::new();
    let mut value = document();
    value["layers"][0]["effects"] = json!([{"type":"kernel","kernel":"tape-tracking-v1",
        "parameters":[4,2,96,4],"hold_frames":2,"seed":17}]);
    let project = root.open(&value);
    let cache = root.cache();
    assert_eq!(
        cache.key(&project, 0).unwrap(),
        cache.key(&project, 1).unwrap()
    );
    assert_eq!(render(&project, 0), render(&project, 1));
    assert_ne!(
        cache.key(&project, 1).unwrap(),
        cache.key(&project, 2).unwrap()
    );
    assert_ne!(render(&project, 1), render(&project, 2));
    value["layers"][0]["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,
        "stagger_frames":0,"duration_frames":4,"iterations":3,"direction":"reverse"},"stagger_index":0}]});
    value["layers"][0]["effects"][0]["clock"] = json!("layer");
    let local = root.open(&value);
    // Equal reverse-local ticks must reuse the same cache key and pixels.
    assert_eq!(cache.key(&local, 0).unwrap(), cache.key(&local, 4).unwrap());
    assert_eq!(render(&local, 0), render(&local, 4));
    value["layers"][0]["effects"][0]["clock"] = json!("owner");
    let owner = root.open(&value);
    assert_ne!(cache.key(&owner, 0).unwrap(), cache.key(&owner, 4).unwrap());
    assert_ne!(render(&owner, 0), render(&owner, 4));
}

#[test]
fn explicit_v9_migration_preserves_legacy_source_and_pixels() {
    let root = Root::new();
    let mut value = document();
    value["schema_version"] = json!(8);
    let old = root.open(&value);
    let source = fs::read(&old.scene_path).unwrap();
    let migrated = migrate_project(&old.scene_path, &root.0.join("v9.json"), 9).unwrap();
    assert_eq!(migrated.scene.schema_version, 9);
    assert_eq!(fs::read(&old.scene_path).unwrap(), source);
    assert_eq!(render(&old, 0), render(&migrated, 0));
    assert!(migrate_project(&migrated.scene_path, &root.0.join("v8.json"), 8).is_err());
    assert!(!root.0.join("v8.json").exists());
}

#[test]
fn liquid_masks_and_glass_refraction_use_sampled_state_before_cache_lookup() {
    let root = Root::new();
    let mut value = document();
    value["layers"][0]["mask"] = json!({"content":{"type":"liquid_field","field":{"smoothness":0,"soft_edge":1,
        "blobs":[{"center":[10,10],"radius":4,"animations":[{"property":"radius","keyframes":[
            {"frame":0,"value":4},{"frame":5,"value":4},{"frame":11,"value":10}]}]}]}}});
    value["layers"][0]["backdrop"] = json!({"sigma":1,"tint":[0.2,0.4,0.6,0.5],
        "refraction":{"amplitude_px":[1,1],"cell_size_px":8,"hold_frames":4}});
    let before = root.open(&value);
    let cache = root.cache();
    assert_eq!(
        cache.key(&before, 0).unwrap(),
        cache.key(&before, 3).unwrap()
    );
    assert_eq!(render(&before, 0), render(&before, 3));
    assert_ne!(
        cache.key(&before, 3).unwrap(),
        cache.key(&before, 4).unwrap()
    );
    value["layers"][0]["mask"]["content"]["field"]["blobs"][0]["animations"][0]["keyframes"][2]["value"] =
        json!(14);
    let future = root.open(&value);
    assert_eq!(
        cache.key(&before, 2).unwrap(),
        cache.key(&future, 2).unwrap()
    );
    assert_eq!(render(&before, 2), render(&future, 2));
    assert_ne!(
        cache.key(&before, 9).unwrap(),
        cache.key(&future, 9).unwrap()
    );
    assert_ne!(render(&before, 9), render(&future, 9));
    let mut invalid = future;
    if let Content::LiquidField { field } =
        &mut invalid.scene.layers[0].mask.as_mut().unwrap().content
    {
        field.blobs[0].animations[0].keyframes[0].value = -1.0;
    }
    // A prior valid frame never bypasses geometry admission for the newly edited scene.
    assert!(cache.key(&invalid, 0).is_err());
}
