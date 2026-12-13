//! Scoped 3D structure edits use the same validated CLI transaction as root edits.
use rve_scene::Content;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "scoped-native-structure-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(path.join("tmp")).unwrap();
        fs::create_dir_all(path.join("cache")).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn edit(&self, source: &str, operations: Value, output: &str) -> std::process::Output {
        fs::write(
            self.path("ops.json"),
            serde_json::to_vec(&json!({"version":1,"operations":operations})).unwrap(),
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .args(["edit"])
            .arg(self.path(source))
            .arg("--ops")
            .arg(self.path("ops.json"))
            .arg("--output")
            .arg(self.path(output))
            .env("TMPDIR", self.path("tmp"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .output()
            .unwrap()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        // Clean only this test-owned SSD directory.
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture(root: &Root) -> (Value, Vec<u8>) {
    let mut scene: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    let mut child = scene["layers"][0].clone();
    child["mask"] = json!({"content":child["content"].clone()});
    scene["compositions"] = json!([{"id":"child","width":320,"height":180,"duration_frames":300,"background":[0,0,0,0],"layers":[child]}]);
    let bytes = serde_json::to_vec(&scene).unwrap();
    rve_scene::parse_scene_bytes(&bytes).unwrap();
    fs::write(root.path("scene.json"), &bytes).unwrap();
    (scene, bytes)
}
fn additions(native: &Value, mask: bool) -> Vec<Value> {
    let mut mesh = native["meshes"][0].clone();
    mesh["id"] = json!("extra-mesh");
    let mut material = native["materials"][0].clone();
    material["id"] = json!("extra-material");
    let mut object = native["objects"][0].clone();
    object["id"] = json!("extra-object");
    object["mesh"] = json!("extra-mesh");
    object["material"] = json!("extra-material");
    // References can be unresolved during the transaction and valid at its end.
    vec![
        json!({"type":"add_scoped_native_object","id":"native-geometry","composition":"child","mask":mask,"object":object}),
        json!({"type":"add_scoped_native_material","id":"native-geometry","composition":"child","mask":mask,"material":material}),
        json!({"type":"add_scoped_native_mesh","id":"native-geometry","composition":"child","mask":mask,"mesh":mesh}),
    ]
}
#[test]
fn scoped_structure_add_remove_roundtrips_and_keeps_owners_distinct() {
    let root = Root::new();
    let (scene, original) = fixture(&root);
    let native = &scene["layers"][0]["content"]["scene"];
    let mut ops = additions(native, false);
    ops.extend(additions(native, true));
    let result = root.edit("scene.json", json!(ops), "added.json");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let added = rve_scene::parse_scene_bytes(&fs::read(root.path("added.json")).unwrap()).unwrap();
    let before = rve_scene::parse_scene_bytes(&original).unwrap();
    assert_eq!(added.layers, before.layers);
    for content in [
        &added.compositions[0].layers[0].content,
        &added.compositions[0].layers[0]
            .mask
            .as_ref()
            .unwrap()
            .content,
    ] {
        let Content::Scene3d { scene } = content else {
            panic!("expected native source")
        };
        assert!(scene.objects.iter().any(|x| x.id == "extra-object"));
        assert!(scene.materials.iter().any(|x| x.id == "extra-material"));
        assert!(scene.meshes.iter().any(|x| x.id == "extra-mesh"));
    }
    let mut remove = Vec::new();
    for mask in [false, true] {
        // Final validation permits references to be cleared later in the same request.
        for (kind, field, value) in [
            ("material", "material_id", "extra-material"),
            ("mesh", "mesh_id", "extra-mesh"),
            ("object", "object_id", "extra-object"),
        ] {
            let mut op = json!({"type":format!("remove_scoped_native_{kind}"),"id":"native-geometry","composition":"child","mask":mask});
            op[field] = json!(value);
            remove.push(op);
        }
    }
    let result = root.edit("added.json", json!(remove), "removed.json");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let after =
        rve_scene::parse_scene_bytes(&fs::read(root.path("removed.json")).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_vec(&after).unwrap(),
        serde_json::to_vec(&before).unwrap()
    );
    assert_eq!(fs::read(root.path("scene.json")).unwrap(), original);
}
#[test]
fn scoped_structure_invalid_requests_do_not_publish_partial_edits() {
    let root = Root::new();
    let (scene, original) = fixture(&root);
    let native = &scene["layers"][0]["content"]["scene"];
    let valid = additions(native, false);
    for (name, bad) in [
        (
            "duplicate",
            json!({"type":"add_scoped_native_mesh","id":"native-geometry","composition":"child","mesh":native["meshes"][0]}),
        ),
        (
            "dangling",
            json!({"type":"remove_scoped_native_mesh","id":"native-geometry","composition":"child","mesh_id":native["meshes"][0]["id"]}),
        ),
        (
            "missing",
            json!({"type":"remove_scoped_native_object","id":"native-geometry","composition":"child","object_id":"absent"}),
        ),
        (
            "owner",
            json!({"type":"remove_scoped_native_material","id":"native-geometry","composition":"absent","material_id":"coral"}),
        ),
        (
            "mask",
            json!({"type":"remove_scoped_native_material","id":"native-geometry","mask":true,"material_id":"coral"}),
        ),
    ] {
        let mut ops = valid.clone();
        ops.push(bad);
        let output = format!("{name}.json");
        let result = root.edit("scene.json", json!(ops), &output);
        assert!(!result.status.success(), "unexpected acceptance: {name}");
        assert!(!root.path(&output).exists());
        assert_eq!(fs::read(root.path("scene.json")).unwrap(), original);
    }
}
