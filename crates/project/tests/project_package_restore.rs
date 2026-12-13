//! Real restore tests for the explicitly limited declared-package profile.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use rve_project::{
    Project,
    project_package::{capture_declared_inputs, restore_declared_inputs},
};
use rve_scene::ResourceLimits;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new(asset_path: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "restore-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        // Fixtures may include nested relative asset paths.
        fs::create_dir_all(root.join(asset_path).parent().unwrap()).unwrap();
        fs::write(
            root.join(asset_path),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#,
        )
        .unwrap();
        let scene = serde_json::json!({"schema_version":3,"name":"restore","width":32,"height":32,"fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,1],"fonts":[],"assets":[{"id":"visual","path":asset_path,"kind":"svg"}],"layers":[]});
        fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
        capture_declared_inputs(
            &root.join("scene.json"),
            &root.join("archive.rvepack"),
            &ResourceLimits::default(),
            1_000_000,
            || false,
        )
        .unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn restores_verified_stream_to_new_project() {
    let f = Fixture::new("visual.svg");
    let output = f.0.join("restored");
    let report = restore_declared_inputs(
        &f.0.join("archive.rvepack"),
        &output,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    )
    .unwrap();
    assert_eq!(report.inputs, 1);
    assert_eq!(
        fs::read(output.join("scene.json")).unwrap(),
        fs::read(f.0.join("scene.json")).unwrap()
    );
    assert_eq!(
        fs::read(output.join("visual.svg")).unwrap(),
        fs::read(f.0.join("visual.svg")).unwrap()
    );
    assert!(Project::open(&output.join("scene.json")).is_ok());
    // Repeated restoration must preserve an already published directory.
    assert!(
        restore_declared_inputs(
            &f.0.join("archive.rvepack"),
            &output,
            &ResourceLimits::default(),
            1_000_000,
            || false
        )
        .is_err()
    );
    assert!(output.join("scene.json").exists());
}

#[test]
fn punctuation_in_valid_asset_path_roundtrips() {
    let f = Fixture::new("assets/photo+1@2.svg");
    let output = f.0.join("restored-punctuation");
    restore_declared_inputs(
        &f.0.join("archive.rvepack"),
        &output,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    )
    .unwrap();
    // Valid scene filenames must remain usable after verified extraction.
    assert_eq!(
        fs::read(output.join("assets/photo+1@2.svg")).unwrap(),
        fs::read(f.0.join("assets/photo+1@2.svg")).unwrap()
    );
    assert!(Project::open(&output.join("scene.json")).is_ok());
}

#[test]
fn corrupted_archive_or_insufficient_budget_never_publishes() {
    let f = Fixture::new("visual.svg");
    let archive = f.0.join("archive.rvepack");
    let output = f.0.join("restored");
    assert!(
        restore_declared_inputs(&archive, &output, &ResourceLimits::default(), 1, || false)
            .is_err()
    );
    assert!(!output.exists());
    let mut bytes = fs::read(&archive).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&archive, bytes).unwrap();
    assert!(
        restore_declared_inputs(
            &archive,
            &output,
            &ResourceLimits::default(),
            1_000_000,
            || false
        )
        .is_err()
    );
    assert!(!output.exists());
}

#[test]
fn unicode_paths_restore_and_reopen_on_the_target_filesystem() {
    let path = "varlık/görsel-I\u{307}şık-çizim.svg";
    let f = Fixture::new(path);
    let output = f.0.join("restored");
    restore_declared_inputs(
        &f.0.join("archive.rvepack"),
        &output,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    )
    .unwrap();
    assert_eq!(
        fs::read(output.join(path)).unwrap(),
        fs::read(f.0.join(path)).unwrap()
    );
    assert!(Project::open(&output.join("scene.json")).is_ok());
}

#[test]
fn actual_unicode_directory_aliases_fail_before_publication() {
    use std::os::unix::fs::MetadataExt;
    let first = "çizim/visual.svg";
    let second = "c\u{327}izim/visual.svg";
    let f = Fixture::new(first);
    fs::create_dir_all(f.0.join(second).parent().unwrap()).unwrap();
    fs::write(f.0.join(second), fs::read(f.0.join(first)).unwrap()).unwrap();
    let first_meta = fs::metadata(f.0.join(first).parent().unwrap()).unwrap();
    let second_meta = fs::metadata(f.0.join(second).parent().unwrap()).unwrap();
    let aliases = (first_meta.dev(), first_meta.ino()) == (second_meta.dev(), second_meta.ino());
    let scene = f.0.join("scene.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    value["assets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id":"second","path":second,"kind":"svg"}));
    fs::write(&scene, serde_json::to_vec(&value).unwrap()).unwrap();
    let archive = f.0.join("unicode-alias.rvepack");
    capture_declared_inputs(
        &scene,
        &archive,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    )
    .unwrap();
    let output = f.0.join("restored");
    let result = restore_declared_inputs(
        &archive,
        &output,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    );
    // Different filesystems may or may not equate these Unicode spellings.
    if aliases {
        assert!(result.is_err());
        assert!(!output.exists());
    } else {
        result.unwrap();
        assert!(Project::open(&output.join("scene.json")).is_ok());
    }
}

#[test]
fn actual_unicode_file_aliases_fail_before_publication() {
    // Check both canonical normalization and non-ASCII case equivalence.
    check_unicode_file_alias("görsel.svg", "go\u{308}rsel.svg");
    check_unicode_file_alias("Örnek.svg", "örnek.svg");
}

fn check_unicode_file_alias(first: &str, second: &str) {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new(first);
    fs::write(f.0.join(second), fs::read(f.0.join(first)).unwrap()).unwrap();
    let first_meta = fs::metadata(f.0.join(first)).unwrap();
    let second_meta = fs::metadata(f.0.join(second)).unwrap();
    let aliases = (first_meta.dev(), first_meta.ino()) == (second_meta.dev(), second_meta.ino());
    let scene = f.0.join("scene.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    value["assets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id":"second","path":second,"kind":"svg"}));
    fs::write(&scene, serde_json::to_vec(&value).unwrap()).unwrap();
    let archive = f.0.join("unicode-file-alias.rvepack");
    capture_declared_inputs(
        &scene,
        &archive,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    )
    .unwrap();
    let output = f.0.join("restored");
    let result = restore_declared_inputs(
        &archive,
        &output,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    );
    // Atomic create_new rejects aliases on the filesystem used for restoration.
    if aliases {
        assert!(result.is_err());
        assert!(!output.exists());
    } else {
        result.unwrap();
        assert!(Project::open(&output.join("scene.json")).is_ok());
    }
}

#[test]
fn final_cancellation_checkpoint_does_not_publish() {
    let f = Fixture::new("visual.svg");
    let count = std::cell::Cell::new(0);
    restore_declared_inputs(
        &f.0.join("archive.rvepack"),
        &f.0.join("baseline"),
        &ResourceLimits::default(),
        1_000_000,
        || {
            count.set(count.get() + 1);
            false
        },
    )
    .unwrap();
    let last = count.replace(0);
    let output = f.0.join("cancelled");
    assert!(
        restore_declared_inputs(
            &f.0.join("archive.rvepack"),
            &output,
            &ResourceLimits::default(),
            1_000_000,
            || {
                count.set(count.get() + 1);
                count.get() == last
            }
        )
        .is_err()
    );
    assert_eq!(count.get(), last);
    assert!(!output.exists());
}

#[test]
fn reserved_storage_and_symlinked_reserved_parent_are_rejected() {
    let f = Fixture::new("visual.svg");
    let hidden = f.0.join(".rve");
    fs::create_dir(&hidden).unwrap();
    let archive = f.0.join("archive.rvepack");
    let limits = ResourceLimits::default();
    assert!(
        restore_declared_inputs(&archive, &hidden.join("out"), &limits, 1_000_000, || false)
            .is_err()
    );
    let alias = f.0.join("alias");
    std::os::unix::fs::symlink(&hidden, &alias).unwrap();
    assert!(
        restore_declared_inputs(&archive, &alias.join("out"), &limits, 1_000_000, || false)
            .is_err()
    );
    assert!(!hidden.join("out").exists());
}

#[test]
fn nested_assets_and_exact_duplicate_declarations_restore() {
    let f = Fixture::new("assets/visual.svg");
    let scene = f.0.join("scene.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    value["assets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id":"copy","path":"assets/visual.svg","kind":"svg"}));
    fs::write(&scene, serde_json::to_vec(&value).unwrap()).unwrap();
    let archive = f.0.join("duplicates.rvepack");
    capture_declared_inputs(
        &scene,
        &archive,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    )
    .unwrap();
    let output = f.0.join("restored");
    restore_declared_inputs(
        &archive,
        &output,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    )
    .unwrap();
    assert_eq!(
        fs::read(output.join("assets/visual.svg")).unwrap(),
        fs::read(f.0.join("assets/visual.svg")).unwrap()
    );
    assert!(Project::open(&output.join("scene.json")).is_ok());
}

#[test]
fn case_aliases_are_rejected_without_publishing() {
    let f = Fixture::new("visual.svg");
    let scene = f.0.join("scene.json");
    fs::write(
        f.0.join("VISUAL.svg"),
        fs::read(f.0.join("visual.svg")).unwrap(),
    )
    .unwrap();
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&scene).unwrap()).unwrap();
    value["assets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id":"case","path":"VISUAL.svg","kind":"svg"}));
    fs::write(&scene, serde_json::to_vec(&value).unwrap()).unwrap();
    let archive = f.0.join("case.rvepack");
    capture_declared_inputs(
        &scene,
        &archive,
        &ResourceLimits::default(),
        1_000_000,
        || false,
    )
    .unwrap();
    let output = f.0.join("restored");
    assert!(
        restore_declared_inputs(
            &archive,
            &output,
            &ResourceLimits::default(),
            1_000_000,
            || false
        )
        .is_err()
    );
    assert!(!output.exists());
    // Failed restore removes only its own private staged files and directory.
    assert!(!fs::read_dir(&f.0).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".rve-bundle-")
    }));
}
