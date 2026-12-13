//! Scene19 frame keys follow only visible owners' scoped font dependencies.

use rve_project::{FrameCache, Project};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const FONT: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        // Keep fixtures and the cache on the project SSD.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "scope-contract-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.ttf"), FONT).unwrap();
        fs::write(root.join("b.ttf"), FONT).unwrap();
        Self(root)
    }
    fn open(&self, scene: &Value) -> Project {
        let path = self.0.join("scene.json");
        fs::write(&path, serde_json::to_vec(scene).unwrap()).unwrap();
        Project::open(&path).unwrap()
    }
    fn cache(&self) -> FrameCache {
        FrameCache::new(&self.0, 1_000_000).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn base() -> Value {
    json!({"schema_version":19,"name":"scoped cache contract","width":64,"height":32,
      "fps":{"numerator":30,"denominator":1},"duration_frames":4,"background":[0,0,0,0],
      "fonts":[{"id":"a","path":"a.ttf","family":"Noto Sans"},
               {"id":"b","path":"b.ttf","family":"Noto Sans"}],
      "font_scope":["a"],"layers":[]})
}

#[test]
fn text_mask_scope_is_keyed_only_when_coverage_is_observable() {
    let root = Fixture::new();
    let cache = root.cache();
    let mut scene = base();
    scene["layers"] = json!([{"id":"shape","content":{"type":"rect","width":48,"height":30},
        "color":[1,1,1,1],"mask":{"content":{"type":"text","text":"A","font":"a","size":24,"max_width":64}}}]);
    let active = cache.key(&root.open(&scene), 0).unwrap();
    scene["font_scope"] = json!(["a", "b"]);
    assert_ne!(active, cache.key(&root.open(&scene), 0).unwrap());
    // Singular mask coverage is empty regardless of its unused font scope.
    scene["layers"][0]["mask"]["transform"] = json!({"scale_x":0});
    let collapsed = cache.key(&root.open(&scene), 0).unwrap();
    scene["font_scope"] = json!(["a"]);
    assert_eq!(collapsed, cache.key(&root.open(&scene), 0).unwrap());
}

#[test]
fn unspecified_nested_scope_inherits_root_not_calling_parent() {
    let root = Fixture::new();
    let cache = root.cache();
    let mut scene = base();
    scene["layers"] = json!([{"id":"parent-instance","content":{"type":"composition","composition":"parent"},"color":[1,1,1,1]}]);
    scene["compositions"] = json!([
      {"id":"parent","width":64,"height":32,"duration_frames":4,"background":[0,0,0,0],"font_scope":["b"],
       "layers":[{"id":"child-instance","content":{"type":"composition","composition":"child"},"color":[1,1,1,1]}]},
      {"id":"child","width":64,"height":32,"duration_frames":4,"background":[0,0,0,0],
       "layers":[{"id":"text","content":{"type":"text","text":"A","font":"a","size":24,"max_width":64},"color":[1,1,1,1]}]}]);
    let key = cache.key(&root.open(&scene), 0).unwrap();
    scene["compositions"][0]["font_scope"] = json!(["b", "a"]);
    assert_eq!(key, cache.key(&root.open(&scene), 0).unwrap());
    scene["font_scope"] = json!(["a", "b"]);
    assert_ne!(key, cache.key(&root.open(&scene), 0).unwrap());
}

#[test]
fn temporal_exposure_collects_font_dependencies_from_all_samples() {
    let root = Fixture::new();
    let cache = root.cache();
    let mut scene = base();
    scene["output"] = json!({"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1}}});
    scene["layers"] = json!([
      {"id":"early","content":{"type":"composition","composition":"first"},"color":[1,1,1,1],"end_frame":1},
      {"id":"late","content":{"type":"composition","composition":"second"},"color":[1,1,1,1],"start_frame":1}]);
    scene["compositions"] = json!([
      {"id":"first","width":64,"height":32,"duration_frames":4,"background":[0,0,0,0],"font_scope":["a"],
       "layers":[{"id":"text","content":{"type":"text","text":"AAA","font":"a","size":24,"max_width":64},"color":[1,1,1,1]}]},
      {"id":"second","width":64,"height":32,"duration_frames":4,"background":[0,0,0,0],"font_scope":["b"],
       "layers":[{"id":"text","content":{"type":"text","text":"AAA","font":"b","size":24,"max_width":64},"color":[1,1,1,1]}]}]);
    let before = root.open(&scene);
    let early_key = cache.key(&before, 0).unwrap();
    let exposure_key = cache.key(&before, 1).unwrap();
    // Only the second owner's font bytes change; the earlier frame does not use that owner.
    let mut altered = FONT.to_vec();
    let count = u16::from_be_bytes([altered[4], altered[5]]) as usize;
    let table = (0..count)
        .map(|i| 12 + 16 * i)
        .find(|&i| &altered[i..i + 4] == b"hmtx")
        .unwrap();
    let offset = u32::from_be_bytes(altered[table + 8..table + 12].try_into().unwrap()) as usize;
    altered[offset + 36 * 4..offset + 36 * 4 + 2].copy_from_slice(&1200_u16.to_be_bytes());
    fs::write(root.0.join("b.ttf"), altered).unwrap();
    let after = root.open(&scene);
    assert_eq!(early_key, cache.key(&after, 0).unwrap());
    assert_ne!(exposure_key, cache.key(&after, 1).unwrap());
    assert_eq!(exposure_key, cache.key(&before, 1).unwrap());
}
