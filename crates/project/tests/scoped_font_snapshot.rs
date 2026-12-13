//! Scene19 captures font files as immutable inputs for rendering and frame caching.

use rve_project::{FrameCache, Project};
use rve_render::{Backend, Frame, Renderer};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static TEMP_ID: AtomicU64 = AtomicU64::new(0);
const FONT: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        // The repository-local temporary directory keeps all fixtures on KIOXIA.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "scope-snapshot-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn render(project: &Project) -> Frame {
    Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
        .unwrap()
        .render(&project.scene, 0)
        .unwrap()
}

#[test]
fn scoped_font_snapshots_survive_mutation_and_deletion_and_reopen_sees_new_bytes() {
    let root = Sandbox::new();
    let body = root.0.join("body.ttf");
    let child = root.0.join("child.ttf");
    fs::write(&body, FONT).unwrap();
    fs::write(&child, FONT).unwrap();
    let scene_path = root.0.join("scene.json");
    let scene = json!({
        "schema_version":19,"name":"scoped snapshot","width":192,"height":96,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"},
                 {"id":"child","path":"child.ttf","family":"Noto Sans"}],
        "font_scope":["body"],
        "layers":[
            {"id":"root_text","content":{"type":"text","text":"AAAA","font":"body","size":30,"max_width":192},
             "color":[1,1,1,1],"transform":{"x":0,"y":0}},
            {"id":"group","content":{"type":"composition","composition":"card"},
             "color":[1,1,1,1],"transform":{"x":0,"y":48}}
        ],
        "compositions":[{"id":"card","width":192,"height":48,"duration_frames":1,
            "background":[0,0,0,0],"font_scope":["child"],
            "layers":[{"id":"child_text","content":{"type":"text","text":"AAAA","font":"child","size":30,"max_width":192},
                       "color":[1,1,1,1]}]}]
    });
    fs::write(&scene_path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let old = Project::open(&scene_path).unwrap();
    let cache = FrameCache::new(&root.0, 1_000_000).unwrap();
    let original_key = cache.key(&old, 0).unwrap();
    let original = render(&old);
    assert!(original.rgba.chunks_exact(4).any(|pixel| pixel[3] != 0));
    cache.store(&original_key, &original).unwrap();

    // Change the advance of A without changing the font family or its glyph outline.
    let mut altered = FONT.to_vec();
    let table_count = u16::from_be_bytes([altered[4], altered[5]]) as usize;
    let table = (0..table_count)
        .map(|index| 12 + 16 * index)
        .find(|&index| &altered[index..index + 4] == b"hmtx")
        .unwrap();
    let offset = u32::from_be_bytes(altered[table + 8..table + 12].try_into().unwrap()) as usize;
    altered[offset + 36 * 4..offset + 36 * 4 + 2].copy_from_slice(&1200_u16.to_be_bytes());
    fs::write(&child, &altered).unwrap();

    // An old capture never reads the changed file when preparing a new renderer or cache key.
    assert_eq!(render(&old), original);
    assert_eq!(cache.key(&old, 0).unwrap(), original_key);
    assert_eq!(
        cache.load(&original_key, 192, 96).unwrap(),
        Some(original.clone())
    );
    let reopened = Project::open(&scene_path).unwrap();
    let changed = render(&reopened);
    assert_ne!(reopened.content_hash, old.content_hash);
    assert_ne!(cache.key(&reopened, 0).unwrap(), original_key);
    assert_ne!(changed, original);
    // The root owner is unaffected; only the child row uses the modified scope.
    let row_bytes = 192 * 48 * 4;
    assert_eq!(&changed.rgba[..row_bytes], &original.rgba[..row_bytes]);
    assert_ne!(&changed.rgba[row_bytes..], &original.rgba[row_bytes..]);

    // Deleting a source after both captures cannot invalidate either in-memory snapshot.
    fs::remove_file(&child).unwrap();
    assert_eq!(render(&old), original);
    assert_eq!(render(&reopened), changed);
    assert_eq!(cache.key(&old, 0).unwrap(), original_key);
    assert!(Project::open(&scene_path).is_err());
}
