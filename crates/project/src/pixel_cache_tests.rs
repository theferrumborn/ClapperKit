//! Effective prepared pixel states, rather than raw cycle declarations, identify cached frames.
use super::*;
use crate::{FrameCache, TEMP_ID};
use rve_render::{Backend, Frame, Renderer};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "pixel-cache-{}-{}",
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
    fn image(&self, indices: [u8; 4], colors: &[[u8; 4]]) {
        fs::write(self.0.join("indexed.png"), indexed_png(indices, colors)).unwrap();
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    // Original fixtures need only standard PNG framing, with no new development dependency.
    let mut crc = !0_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320_u32.wrapping_mul(crc & 1));
        }
    }
    !crc
}
fn chunk(output: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    output.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let start = output.len();
    output.extend_from_slice(kind);
    output.extend_from_slice(payload);
    let crc = crc32(&output[start..]);
    output.extend_from_slice(&crc.to_be_bytes());
}
pub(super) fn indexed_png(indices: [u8; 4], colors: &[[u8; 4]]) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(
        &mut bytes,
        b"IHDR",
        &[0, 0, 0, 2, 0, 0, 0, 2, 8, 3, 0, 0, 0],
    );
    let rgb = colors
        .iter()
        .flat_map(|color| color[..3].iter().copied())
        .collect::<Vec<_>>();
    chunk(&mut bytes, b"PLTE", &rgb);
    let alpha = colors.iter().map(|color| color[3]).collect::<Vec<_>>();
    chunk(&mut bytes, b"tRNS", &alpha);
    let raw = [0, indices[0], indices[1], 0, indices[2], indices[3]];
    // A literal uncompressed zlib block supplies independently declared row-major indices.
    let mut zlib = vec![0x78, 0x01, 0x01, 6, 0, 0xf9, 0xff];
    zlib.extend_from_slice(&raw);
    let (mut a, mut b) = (1_u32, 0_u32);
    for byte in raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    chunk(&mut bytes, b"IDAT", &zlib);
    chunk(&mut bytes, b"IEND", &[]);
    bytes
}

fn colors() -> [[u8; 4]; 3] {
    [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]
}
fn document() -> Value {
    json!({"schema_version":12,"name":"Original pixel cache proof","width":12,"height":8,
        "fps":{"numerator":60,"denominator":1},"duration_frames":60,"seed":17,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"sprite",
        "content":{"type":"rect","width":4,"height":4},
        "transform":{"x":1,"y":1},"color":[1,0,0,1]}]})
}
fn cycle(length: u16, rate: u32) -> Value {
    json!({"start":0,"length":length,"rate_hz":{"numerator":rate,"denominator":1}})
}
fn indexed(value: &mut Value) {
    value["assets"] = json!([{"id":"indexed","path":"indexed.png","kind":"png"}]);
    value["layers"][0]["content"] = json!({"type":"indexed_image","asset":"indexed",
        "width":6,"height":6,"palette":{"type":"embedded","cycle":cycle(3,12)}});
    value["layers"][0]["color"] = json!([1, 1, 1, 1]);
}
fn quantize(value: &mut Value) {
    value["layers"][0]["effects"] = json!([{"type":"palette_quantize",
        "palette":{"colors":colors(),"cycle":cycle(3,12)}}]);
}
fn key_and_frame(project: &Project, cache: &FrameCache, frame: u64) -> (String, Frame) {
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
    let key = cache
        .key_with_prepared(project, &prepared, "pixel-test-cpu")
        .unwrap();
    let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
    (key, image)
}

#[test]
fn legacy_bilinear_shape_is_unchanged_and_explicit_nearest_changes_state() {
    let root = Root::new();
    root.image([0, 1, 2, 0], &colors());
    let cache = root.cache();
    let mut value = document();
    indexed(&mut value);
    value["schema_version"] = json!(11);
    value["layers"][0]["content"] = json!({"type":"image","asset":"indexed","width":5,"height":5});
    let legacy = root.open(&value);
    let expected = key_and_frame(&legacy, &cache, 0);
    let mut renderer =
        Renderer::new_with_inputs(&legacy.scene, legacy.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&legacy.scene, 0).unwrap();
    let state = for_prepared(&legacy, &prepared).unwrap().value;
    assert!(state.get("pixel_canvas").is_none());
    assert!(state["layers"][0].get("raster").is_none());
    value["schema_version"] = json!(12);
    value["layers"][0]["sampling"] = json!({"source":"bilinear"});
    assert_eq!(key_and_frame(&root.open(&value), &cache, 0), expected);
    value["layers"][0]["sampling"] = json!({"source":"nearest"});
    let nearest = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(nearest.0, expected.0);
    assert_ne!(nearest.1, expected.1);
}

#[test]
fn indexed_cycles_reuse_modulo_states_and_omit_raw_cycle_declarations() {
    let root = Root::new();
    root.image([0, 1, 2, 0], &colors());
    let cache = root.cache();
    let mut value = document();
    indexed(&mut value);
    let project = root.open(&value);
    let initial = key_and_frame(&project, &cache, 0);
    assert_eq!(key_and_frame(&project, &cache, 4), initial);
    assert_eq!(key_and_frame(&project, &cache, 15), initial);
    let next = key_and_frame(&project, &cache, 5);
    assert_ne!(initial.0, next.0);
    assert_ne!(initial.1, next.1);
    cache.store(&initial.0, &initial.1).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    for frame in [15, 5, 4, 0] {
        let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
        let key = cache
            .key_with_prepared(&project, &prepared, "pixel-test-cpu")
            .unwrap();
        let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
        if frame != 5 {
            assert_eq!((key.clone(), image), initial);
            assert_eq!(cache.load(&key, 12, 8).unwrap(), Some(initial.1.clone()));
        }
    }
    value["layers"][0]["content"]["palette"]["cycle"]["rate_hz"]["numerator"] = json!(6);
    value["layers"][0]["content"]["palette"]["cycle"]["clock"] = json!("layer");
    assert_eq!(key_and_frame(&root.open(&value), &cache, 0), initial);
    // Different base declarations produce exactly the same effective indexed lookup at this sample.
    value["layers"][0]["content"]["palette"] = json!({"type":"override","palette":{
        "colors":[colors()[2],colors()[0],colors()[1]],
        "cycle":{"start":0,"length":3,"rate_hz":{"numerator":12,"denominator":1},"phase_offset":1}}});
    assert_eq!(key_and_frame(&root.open(&value), &cache, 0), initial);
}

#[test]
fn quantizer_keeps_base_classification_but_reuses_equal_effective_cycle_phases() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    quantize(&mut value);
    let project = root.open(&value);
    let initial = key_and_frame(&project, &cache, 0);
    assert_eq!(key_and_frame(&project, &cache, 15), initial);
    let changed = key_and_frame(&project, &cache, 5);
    assert_ne!(changed.0, initial.0);
    assert_ne!(changed.1, initial.1);
    value["layers"][0]["effects"][0]["palette"]["cycle"]["rate_hz"]["numerator"] = json!(6);
    assert_eq!(key_and_frame(&root.open(&value), &cache, 0), initial);
    // Unlike indexed paint, nearest-color classification still depends on the fixed base order.
    value["layers"][0]["effects"][0]["palette"]["colors"] =
        json!([colors()[2], colors()[0], colors()[1]]);
    value["layers"][0]["effects"][0]["palette"]["cycle"]["phase_offset"] = json!(1);
    let reordered = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(reordered.0, initial.0);
    assert_ne!(reordered.1, initial.1);
    value["layers"][0]["color"] = json!([1, 0, 0, 0.5]);
    let preserved = key_and_frame(&root.open(&value), &cache, 0);
    value["layers"][0]["effects"][0]["alpha"] = json!({"type":"binary","threshold":0.5});
    let binary = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(binary.0, preserved.0);
    assert_ne!(binary.1, preserved.1);
}

#[test]
fn independently_cycled_indexed_masks_contribute_their_own_prepared_state() {
    let root = Root::new();
    root.image([0, 1, 1, 0], &[[255, 0, 0, 255], [0, 255, 0, 0]]);
    let cache = root.cache();
    let mut value = document();
    value["assets"] = json!([{"id":"indexed","path":"indexed.png","kind":"png"}]);
    value["layers"][0]["mask"] = json!({"content":{"type":"indexed_image","asset":"indexed",
        "width":5,"height":5,"palette":{"type":"embedded","cycle":cycle(2,12)}}});
    let project = root.open(&value);
    let initial = key_and_frame(&project, &cache, 0);
    assert_eq!(key_and_frame(&project, &cache, 10), initial);
    let next = key_and_frame(&project, &cache, 5);
    assert_ne!(next.0, initial.0);
    assert_ne!(next.1, initial.1);
    value["layers"][0]["sampling"] = json!({"mask":"bilinear"});
    let bilinear = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(bilinear.0, initial.0);
    assert_ne!(bilinear.1, initial.1);
}

#[test]
fn congruent_grid_origins_and_inactive_outline_grid_effects_reuse_identity() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    let initial = key_and_frame(&root.open(&value), &cache, 0);
    value["layers"][0]["effects"] = json!([
        {"type":"pixel_grid","cell_px":[1,1],"origin_px":[i32::MIN,i32::MAX],"edge":"clamp"},
        {"type":"alpha_outline","radius_px":0,"color":[1,1,0,1],"placement":"both"},
        {"type":"alpha_outline","radius_px":2,"color":[1,1,0,0]}
    ]);
    assert_eq!(key_and_frame(&root.open(&value), &cache, 0), initial);
    value["layers"][0]["effects"] =
        json!([{"type":"pixel_grid","cell_px":[3,2],"origin_px":[-1,3]}]);
    let grid = key_and_frame(&root.open(&value), &cache, 0);
    value["layers"][0]["effects"][0]["origin_px"] = json!([2, 1]);
    assert_eq!(key_and_frame(&root.open(&value), &cache, 0), grid);
    value["layers"][0]["effects"][0]["origin_px"] = json!([1, 1]);
    let shifted = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(shifted.0, grid.0);
    assert_ne!(shifted.1, grid.1);
    value["layers"][0]["effects"] =
        json!([{"type":"alpha_outline","radius_px":1,"color":[0,1,0,1]}]);
    let outlined = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(outlined.0, initial.0);
    assert_ne!(outlined.1, initial.1);
}

#[test]
fn root_and_native_child_final_palettes_affect_empty_owner_states() {
    let root = Root::new();
    let cache = root.cache();
    let mut value = document();
    value["layers"] = json!([]);
    value["background"] = json!([1, 0, 0, 0.5]);
    let canvas =
        json!({"cell_px":[1,1],"palette":{"colors":[colors()[0],colors()[1]],"cycle":cycle(2,12)}});
    value["output"] = json!({"pixel_canvas":canvas});
    let project = root.open(&value);
    let initial = key_and_frame(&project, &cache, 0);
    assert_eq!(key_and_frame(&project, &cache, 10), initial);
    let next = key_and_frame(&project, &cache, 5);
    assert_ne!(next.0, initial.0);
    assert_ne!(next.1, initial.1);
    value["output"]["pixel_canvas"]["alpha_threshold"] = json!(0.75);
    let transparent = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(transparent.0, initial.0);
    assert!(transparent.1.rgba.iter().all(|byte| *byte == 0));
    // A child finalizer runs at its native owner before ordinary parent composition sampling.
    value.as_object_mut().unwrap().remove("output");
    value["background"] = json!([0, 0, 0, 0]);
    value["layers"] = json!([{"id":"child","content":{"type":"composition","composition":"native"},"color":[1,1,1,1]}]);
    value["compositions"] = json!([{"id":"native","width":8,"height":8,"duration_frames":60,
        "background":[1,0,0,1],"layers":[],"pixel_canvas":canvas}]);
    let child = root.open(&value);
    let child_initial = key_and_frame(&child, &cache, 0);
    assert_eq!(key_and_frame(&child, &cache, 10), child_initial);
    let child_next = key_and_frame(&child, &cache, 5);
    assert_ne!(child_next.0, child_initial.0);
    assert_ne!(child_next.1, child_initial.1);
}

#[test]
fn changed_original_indices_and_visible_palette_bytes_invalidate_input_identity() {
    let root = Root::new();
    root.image([0, 1, 2, 0], &colors());
    let cache = root.cache();
    let mut value = document();
    indexed(&mut value);
    let initial = key_and_frame(&root.open(&value), &cache, 0);
    root.image([1, 0, 2, 0], &colors());
    let reordered = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(reordered.0, initial.0);
    assert_ne!(reordered.1, initial.1);
    let mut changed = colors();
    changed[1] = [255, 255, 0, 255];
    root.image([1, 0, 2, 0], &changed);
    let recolored = key_and_frame(&root.open(&value), &cache, 0);
    assert_ne!(recolored.0, reordered.0);
    assert_ne!(recolored.1, reordered.1);
}

#[test]
fn reused_renderer_rejects_new_invalid_bindings_before_cached_output_can_be_reused() {
    let root = Root::new();
    root.image([0, 1, 2, 0], &colors());
    let cache = root.cache();
    let mut value = document();
    indexed(&mut value);
    let mut project = root.open(&value);
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, 0).unwrap();
    let key = cache
        .key_with_prepared(&project, &prepared, "pixel-test-cpu")
        .unwrap();
    let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
    cache.store(&key, &image).unwrap();
    drop(prepared);
    let Content::IndexedImage { palette, .. } = &mut project.scene.layers[0].content else {
        unreachable!()
    };
    *palette = rve_scene::IndexedPalette::Override {
        palette: rve_scene::Palette {
            colors: vec![[255, 0, 0, 255]],
            cycle: None,
        },
    };
    // Syntax is valid; the retained native max_index still proves this override binding cannot fit.
    project.scene.validate().unwrap();
    assert!(renderer.prepare_frame(&project.scene, 0).is_err());
    assert!(cache.key(&project, 0).is_err());
    assert_eq!(cache.load(&key, 12, 8).unwrap(), Some(image));
}

#[test]
fn large_exact_cycle_phases_reduce_before_cache_state_is_built() {
    let root = Root::new();
    root.image([0, 1, 2, 0], &colors());
    let cache = root.cache();
    let mut value = document();
    indexed(&mut value);
    value["fps"] = json!({"numerator":1,"denominator":1});
    value["duration_frames"] = json!(u64::MAX);
    value["layers"][0]["content"]["palette"]["cycle"] = cycle(2, u32::MAX);
    let project = root.open(&value);
    let initial = key_and_frame(&project, &cache, 0);
    // At fps1, an odd integer rate preserves frame parity even when held ticks exceed u64.
    assert_eq!(key_and_frame(&project, &cache, u64::MAX - 1), initial);
    let odd = key_and_frame(&project, &cache, u64::MAX - 2);
    assert_ne!(odd.0, initial.0);
    assert_ne!(odd.1, initial.1);
}
