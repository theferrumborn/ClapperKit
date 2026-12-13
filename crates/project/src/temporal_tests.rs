//! Exposure cache keys describe ordered admitted states and their active dependency union.
use super::*;
use rve_render::{RenderError, kernels::KernelContext};
use serde_json::Value;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "temporal-project-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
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
    json!({"schema_version":10,"name":"Original exposure cache proof","width":64,"height":24,
        "fps":{"numerator":60,"denominator":1},"duration_frames":8,"seed":17,
        "background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"bar","content":{"type":"rect","width":4,"height":4},
            "transform":{"x":8,"y":8},"color":[0.3,0.7,0.9,1]}]})
}
fn blur(value: &mut Value, samples: u8, numerator: u32, denominator: u32) {
    value["output"] = json!({"temporal":{"type":"motion_blur","samples":samples,
        "shutter":{"numerator":numerator,"denominator":denominator},"boundary":"clamp"}});
}
fn key_and_frame(project: &Project, cache: &FrameCache, frame: u64) -> (String, Frame) {
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
    let key = cache
        .key_with_prepared(project, &prepared, "test-cpu")
        .unwrap();
    let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
    (key, image)
}

#[test]
fn absent_and_zero_width_exposures_reuse_the_same_integral_pixels_and_key() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    let ordinary = root.open(&value);
    let (ordinary_key, ordinary_frame) = key_and_frame(&ordinary, &cache, 3);
    blur(&mut value, 16, 0, 1024);
    let zero = root.open(&value);
    let mut renderer =
        Renderer::new_with_inputs(&zero.scene, zero.render_inputs.clone(), Backend::Cpu).unwrap();
    let prepared = renderer.prepare_frame(&zero.scene, 3).unwrap();
    assert!(!prepared.is_temporal());
    assert_eq!(prepared.samples().len(), 1);
    assert_eq!(
        cache
            .key_with_prepared(&zero, &prepared, "test-cpu")
            .unwrap(),
        ordinary_key
    );
    assert_eq!(
        renderer.render_prepared(&zero.scene, &prepared).unwrap(),
        ordinary_frame
    );
}

#[test]
fn ordered_fractional_states_differ_even_when_the_average_pose_is_the_same() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["layers"][0]["animations"] =
        json!([{"property":"x","keyframes":[{"frame":0,"value":2},{"frame":7,"value":58}]}]);
    blur(&mut value, 2, 1, 1);
    let sparse = root.open(&value);
    let (sparse_key, sparse_frame) = key_and_frame(&sparse, &cache, 3);
    blur(&mut value, 8, 1, 1);
    let dense = root.open(&value);
    let (dense_key, dense_frame) = key_and_frame(&dense, &cache, 3);
    // Both shutters have mean X26; two opaque subposes and eight subposes have different edge profiles.
    assert_ne!(sparse_key, dense_key);
    assert_ne!(sparse_frame, dense_frame);
    assert_eq!(dense_key, key_and_frame(&dense, &cache, 3).0);
}

#[test]
fn static_and_high_u64_held_exposures_reuse_without_raw_frame_dependencies() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    blur(&mut value, 4, 1, 1);
    let project = root.open(&value);
    assert_eq!(
        cache.key(&project, 2).unwrap(),
        cache.key(&project, 5).unwrap()
    );
    let high = (1_u64 << 53) + 2;
    value["duration_frames"] = json!(high + 10);
    value["layers"][0]["effects"] =
        json!([{"type":"grain","amount":0.3,"seed":u64::MAX,"hold_frames":4}]);
    let held = root.open(&value);
    assert_eq!(
        cache.key(&held, high).unwrap(),
        cache.key(&held, high + 1).unwrap()
    );
    assert_ne!(
        cache.key(&held, high + 1).unwrap(),
        cache.key(&held, high + 2).unwrap()
    );
}

#[test]
fn dependency_union_includes_a_source_visible_only_before_the_center_sample() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    blur(&mut value, 2, 1, 1);
    value["assets"] = json!([{"id":"brief","path":"brief.svg","kind":"svg"}]);
    value["layers"] = json!([{"id":"flash","start_frame":2,"end_frame":3,"color":[1,1,1,1],
        "content":{"type":"svg","asset":"brief","width":4,"height":4},"transform":{"x":8,"y":8}}]);
    fs::write(
        root.0.join("brief.svg"),
        br#"<svg width="4" height="4"><rect width="4" height="4" fill="red"/></svg>"#,
    )
    .unwrap();
    let red = root.open(&value);
    let (red_key, red_frame) = key_and_frame(&red, &cache, 3);
    assert!(red_frame.rgba.chunks_exact(4).any(|pixel| pixel[3] == 128));
    fs::write(
        root.0.join("brief.svg"),
        br#"<svg width="4" height="4"><rect width="4" height="4" fill="lime"/></svg>"#,
    )
    .unwrap();
    let green = root.open(&value);
    let (green_key, green_frame) = key_and_frame(&green, &cache, 3);
    assert_ne!(red_key, green_key);
    assert_ne!(red_frame, green_frame);
    value["layers"][0]["start_frame"] = json!(0);
    value["layers"][0]["end_frame"] = json!(2);
    let inactive_green = root.open(&value);
    let inactive_key = cache.key(&inactive_green, 3).unwrap();
    fs::write(
        root.0.join("brief.svg"),
        br#"<svg width="4" height="4"><rect width="4" height="4" fill="red"/></svg>"#,
    )
    .unwrap();
    let inactive_red = root.open(&value);
    assert_eq!(inactive_key, cache.key(&inactive_red, 3).unwrap());
}

#[test]
fn invalid_noncenter_liquid_sample_is_rejected_before_a_center_cache_can_be_reused() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["layers"][0]["content"] = json!({"type":"liquid_field","field":{"smoothness":0,"soft_edge":0,
        "blobs":[{"center":[0,0],"radius":1,"animations":[{"property":"radius","keyframes":[
            {"frame":2,"value":1,"easing":{"type":"elastic"}},{"frame":3,"value":0.001}]}]}]}});
    let center = root.open(&value);
    let (center_key, center_frame) = key_and_frame(&center, &cache, 3);
    cache.store(&center_key, &center_frame).unwrap();
    blur(&mut value, 2, 1, 1);
    let exposed = root.open(&value);
    exposed.scene.evaluate_tree(3).unwrap();
    let error = cache.key(&exposed, 3).unwrap_err().to_string();
    assert!(error.contains("radius"), "{error}");
    assert!(cache.load(&center_key, 64, 24).unwrap().is_some());
}

fn copy_kernel(
    _: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    _: &[f32],
) -> Result<(), RenderError> {
    output.copy_from_slice(input);
    Ok(())
}
#[test]
fn prepared_keys_reject_foreign_scene_and_immutable_input_snapshots() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["schema_version"] = json!(9);
    let project = root.open(&value);
    let foreign = project.scene.clone();
    let mut renderer =
        Renderer::new_with_inputs(&foreign, project.render_inputs.clone(), Backend::Cpu).unwrap();
    let prepared = renderer.prepare_frame(&foreign, 2).unwrap();
    assert!(
        cache
            .key_with_prepared(&project, &prepared, "test-cpu")
            .is_err()
    );
    let mut builder = TrustedKernelRegistry::builder_with_builtins();
    builder
        .register(
            rve_scene::KernelSpec {
                id: "unused-host-v1".into(),
                version: "1".into(),
                cpu_version: "1".into(),
                parameters: vec![],
                work_per_pixel: 1,
                time_dependent: false,
            },
            "fn kernel_pixel(index:u32,pixel:vec4<f32>)->vec4<f32>{return pixel;}".into(),
            copy_kernel,
        )
        .unwrap();
    let mut inputs = project.render_inputs.clone();
    inputs.kernels = builder.build();
    let mut renderer = Renderer::new_with_inputs(&project.scene, inputs, Backend::Cpu).unwrap();
    let prepared = renderer.prepare_frame(&project.scene, 2).unwrap();
    assert!(
        cache
            .key_with_prepared(&project, &prepared, "test-cpu")
            .is_err()
    );
}

#[test]
fn input_fingerprints_distinguish_roles_and_ambiguous_byte_concatenations() {
    let mut first = RendererInputs::default();
    first
        .font_bytes
        .insert("a".into(), Arc::from(b"bc".as_slice()));
    let mut second = RendererInputs::default();
    second
        .font_bytes
        .insert("ab".into(), Arc::from(b"c".as_slice()));
    let mut asset = RendererInputs::default();
    asset
        .asset_bytes
        .insert("a".into(), Arc::from(b"bc".as_slice()));
    assert_ne!(first.fingerprint(), second.fingerprint());
    assert_ne!(first.fingerprint(), asset.fingerprint());
    assert_eq!(first.fingerprint(), first.clone().fingerprint());
}
