//! Public declared assets must not archive reserved engine storage.
#![cfg(unix)]

use rve_project::project_package::{
    capture_declared_inputs, capture_declared_inputs_with_extras, capture_managed_inputs,
    verify_declared_inputs,
};
use rve_scene::ResourceLimits;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "package-reserved-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(path.join(".rve")).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scene(role: &str, path: &str) -> serde_json::Value {
    let mut value = serde_json::json!({"schema_version":3,"name":"reserved","width":32,"height":32,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,1],
        "fonts":[],"assets":[],"layers":[]});
    match role {
        "font" => {
            value["fonts"] = serde_json::json!([{"id":"font","path":path,"family":"Noto Sans"}])
        }
        "visual" => value["assets"] = serde_json::json!([{"id":"image","path":path,"kind":"svg"}]),
        "audio" => {
            value["audio"] = serde_json::json!({"sample_rate":1000,"channels":1,
            "assets":[{"id":"sound","path":path}],"tracks":[]})
        }
        _ => unreachable!(),
    }
    value
}

fn payload(role: &str) -> Vec<u8> {
    match role {
        "font" => include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
        "visual" => br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#.to_vec(),
        "audio" => {
            let mut wav = Vec::new();
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&2036u32.to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&1000u32.to_le_bytes());
            wav.extend_from_slice(&2000u32.to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&2000u32.to_le_bytes());
            wav.extend_from_slice(&[0; 2000]);
            wav
        }
        _ => unreachable!(),
    }
}

#[test]
fn all_package_versions_reject_direct_and_linked_private_scene_inputs() {
    for role in ["font", "visual", "audio"] {
        for alias in ["direct", "symlink", "hardlink"] {
            let f = Fixture::new();
            fs::write(f.0.join(".rve/secret"), payload(role)).unwrap();
            let path = match alias {
                "symlink" => {
                    // A public-looking asset must not expose private engine storage.
                    std::os::unix::fs::symlink(".rve/secret", f.0.join("public.svg")).unwrap();
                    "public.svg"
                }
                "hardlink" => {
                    fs::hard_link(f.0.join(".rve/secret"), f.0.join("public.svg")).unwrap();
                    "public.svg"
                }
                _ => ".rve/secret",
            };
            let scene_path = f.0.join("scene.json");
            fs::write(&scene_path, serde_json::to_vec(&scene(role, path)).unwrap()).unwrap();
            // Verify the fixture reaches package-specific admission rather than failing scene loading.
            assert!(
                rve_project::Project::open(&scene_path).is_ok(),
                "role={role} alias={alias}"
            );
            for version in 1..=3 {
                let destination = f.0.join(format!("out{version}.rvepack"));
                let limits = ResourceLimits::default();
                let result = match version {
                    1 => capture_declared_inputs(
                        &scene_path,
                        &destination,
                        &limits,
                        5_000_000,
                        || false,
                    ),
                    2 => capture_declared_inputs_with_extras(
                        &scene_path,
                        &destination,
                        &limits,
                        5_000_000,
                        &[],
                        0,
                        || false,
                    ),
                    3 => capture_managed_inputs(
                        &scene_path,
                        &destination,
                        &limits,
                        5_000_000,
                        &[],
                        0,
                        0,
                        || false,
                    ),
                    _ => unreachable!(),
                };
                assert!(
                    result.is_err(),
                    "role={role} alias={alias} version={version}"
                );
                assert!(!destination.exists());
            }
        }
    }
}

#[test]
fn verifier_rejects_lexically_reserved_scene_inputs() {
    let f = Fixture::new();
    let value = scene("visual", ".rve/secret");
    let scene_bytes = serde_json::to_vec(&value).unwrap();
    let data = payload("visual");
    let manifest = serde_json::json!({"format_version":1,"scope":"declared-scene-font-visual-audio-only",
        "scene_bytes":scene_bytes.len(),"scene_blake3":blake3::hash(&scene_bytes).to_hex().to_string(),
        "inputs":[{"role":"visual","id":"image","path":".rve/secret","bytes":data.len(),
            "blake3":blake3::hash(&data).to_hex().to_string()}]});
    let json = serde_json::to_vec(&manifest).unwrap();
    let mut archive = b"RVEDECL1".to_vec();
    archive.extend_from_slice(&(json.len() as u64).to_le_bytes());
    archive.extend_from_slice(&json);
    archive.extend_from_slice(&scene_bytes);
    archive.extend_from_slice(&data);
    let path = f.0.join("forged.rvepack");
    fs::write(&path, archive).unwrap();
    assert!(
        verify_declared_inputs(&path, &ResourceLimits::default(), 1_000_000, || false).is_err()
    );
}

#[test]
fn explicit_extra_cannot_capture_private_hardlink() {
    let f = Fixture::new();
    fs::write(f.0.join(".rve/secret"), b"private data").unwrap();
    fs::hard_link(f.0.join(".rve/secret"), f.0.join("public.txt")).unwrap();
    let mut value = scene("visual", "visual.svg");
    value["assets"] = serde_json::json!([]);
    let scene_path = f.0.join("scene.json");
    fs::write(&scene_path, serde_json::to_vec(&value).unwrap()).unwrap();
    let destination = f.0.join("out.rvepack");
    let extras = vec!["public.txt".to_owned()];
    // Extra files are opened separately from declared render inputs.
    assert!(
        capture_declared_inputs_with_extras(
            &scene_path,
            &destination,
            &ResourceLimits::default(),
            1_000_000,
            &extras,
            1000,
            || false
        )
        .is_err()
    );
    assert!(!destination.exists());
}

#[test]
fn swapped_public_symlink_cannot_publish_a_private_snapshot() {
    let f = Fixture::new();
    let secret = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4"/></svg>"#;
    fs::write(f.0.join(".rve/secret"), secret).unwrap();
    fs::write(f.0.join("clean.svg"), payload("visual")).unwrap();
    std::os::unix::fs::symlink(".rve/secret", f.0.join("public.svg")).unwrap();
    let scene_path = f.0.join("scene.json");
    fs::write(
        &scene_path,
        serde_json::to_vec(&scene("visual", "public.svg")).unwrap(),
    )
    .unwrap();
    let destination = f.0.join("out.rvepack");
    let checks = std::cell::Cell::new(0);
    let result = capture_declared_inputs(
        &scene_path,
        &destination,
        &ResourceLimits::default(),
        1_000_000,
        || {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                // The first check is before Project capture; the second is after it.
                fs::remove_file(f.0.join("public.svg")).unwrap();
                std::os::unix::fs::symlink("clean.svg", f.0.join("public.svg")).unwrap();
            }
            false
        },
    );
    assert!(result.is_err());
    assert!(!destination.exists());
}

#[test]
fn unchanged_in_root_public_symlink_remains_usable() {
    let f = Fixture::new();
    fs::write(f.0.join("visual.svg"), payload("visual")).unwrap();
    std::os::unix::fs::symlink("visual.svg", f.0.join("public.svg")).unwrap();
    let scene_path = f.0.join("scene.json");
    fs::write(
        &scene_path,
        serde_json::to_vec(&scene("visual", "public.svg")).unwrap(),
    )
    .unwrap();
    assert!(
        capture_declared_inputs(
            &scene_path,
            &f.0.join("out.rvepack"),
            &ResourceLimits::default(),
            1_000_000,
            || false
        )
        .is_ok()
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn search_only_directory_allows_declared_asset_and_extra_capture() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let directory = f.0.join("assets");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("visual.svg"), payload("visual")).unwrap();
    fs::write(directory.join("license.txt"), b"license").unwrap();
    let scene_path = f.0.join("scene.json");
    fs::write(
        &scene_path,
        serde_json::to_vec(&scene("visual", "assets/visual.svg")).unwrap(),
    )
    .unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o111)).unwrap();
    // Verify the environment enforces the missing read permission; root may bypass it.
    if fs::read_dir(&directory).is_ok() {
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        eprintln!("search-only permission check skipped: caller can list directory");
        return;
    }
    eprintln!("search-only permission enforced; exercising capture without listing access");
    let extras = vec!["assets/license.txt".to_owned()];
    let result = capture_declared_inputs_with_extras(
        &scene_path,
        &f.0.join("out.rvepack"),
        &ResourceLimits::default(),
        1_000_000,
        &extras,
        100,
        || false,
    );
    // Restore permissions before any assertion, allowing fixture cleanup on failure.
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.is_ok(), "search-only directory rejected: {result:?}");
}
