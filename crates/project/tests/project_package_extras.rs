//! Version 2 explicitly selected extras remain bounded and survive restore.

use rve_project::project_package::{capture_declared_inputs_with_extras, verify_declared_inputs};
use rve_scene::ResourceLimits;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "package-extras-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(root.join("assets/fonts")).unwrap();
        fs::write(root.join("scene.json"), br#"{"schema_version":3,"name":"extra","width":32,"height":32,"fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,1],"fonts":[],"layers":[]}"#).unwrap();
        fs::write(root.join("assets/fonts/OFL.txt"), b"license text\n").unwrap();
        fs::write(root.join("assets/fonts/license terms.txt"), b"terms\n").unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn explicit_license_is_verified_and_restored() {
    let f = Fixture::new();
    let output = f.0.join("archive.rvepack");
    let limits = ResourceLimits::default();
    let extras = vec![
        "assets/fonts/OFL.txt".to_string(),
        "assets/fonts/license terms.txt".to_string(),
    ];
    capture_declared_inputs_with_extras(
        &f.0.join("scene.json"),
        &output,
        &limits,
        1_000_000,
        &extras,
        1000,
        || false,
    )
    .unwrap();
    assert_eq!(&fs::read(&output).unwrap()[..8], b"RVEDECL2");
    let report = verify_declared_inputs(&output, &limits, 1_000_000, || false).unwrap();
    assert_eq!(report.format, "RVEDECL2");
    assert_eq!(report.inputs, 2);
    // Input selection order does not change the encoded archive.
    let second = f.0.join("second.rvepack");
    let reversed: Vec<_> = extras.iter().rev().cloned().collect();
    capture_declared_inputs_with_extras(
        &f.0.join("scene.json"),
        &second,
        &limits,
        1_000_000,
        &reversed,
        1000,
        || false,
    )
    .unwrap();
    assert_eq!(fs::read(&output).unwrap(), fs::read(second).unwrap());
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let restored = f.0.join("restored");
        rve_project::project_package::restore_declared_inputs(
            &output,
            &restored,
            &limits,
            1_000_000,
            || false,
        )
        .unwrap();
        assert_eq!(
            fs::read(restored.join("assets/fonts/OFL.txt")).unwrap(),
            b"license text\n"
        );
        assert_eq!(
            fs::read(restored.join("assets/fonts/license terms.txt")).unwrap(),
            b"terms\n"
        );
    }
    let mut data = fs::read(&output).unwrap();
    *data.last_mut().unwrap() ^= 1;
    fs::write(&output, data).unwrap();
    assert!(verify_declared_inputs(&output, &limits, 1_000_000, || false).is_err());
}

#[test]
fn extra_limits_paths_and_existing_destination_fail_closed() {
    let f = Fixture::new();
    let scene = f.0.join("scene.json");
    let output = f.0.join("archive.rvepack");
    let limits = ResourceLimits::default();
    for extras in [
        vec!["../escape".into()],
        vec![".rve/secret".into()],
        vec!["scene.json".into()],
        vec!["assets/fonts/OFL.txt".into(), "assets/fonts/OFL.txt".into()],
    ] {
        assert!(
            capture_declared_inputs_with_extras(
                &scene,
                &output,
                &limits,
                1_000_000,
                &extras,
                1000,
                || false
            )
            .is_err()
        );
        assert!(!output.exists());
    }
    assert!(
        capture_declared_inputs_with_extras(
            &scene,
            &output,
            &limits,
            1_000_000,
            &["assets/fonts/OFL.txt".into()],
            2,
            || false
        )
        .is_err()
    );
    assert!(!output.exists());
    // Neither each individual size nor a valid path may bypass the aggregate limit.
    assert!(
        capture_declared_inputs_with_extras(
            &scene,
            &output,
            &limits,
            1_000_000,
            &[
                "assets/fonts/OFL.txt".into(),
                "assets/fonts/license terms.txt".into()
            ],
            15,
            || false
        )
        .is_err()
    );
    assert!(!output.exists());
    assert!(
        capture_declared_inputs_with_extras(
            &scene,
            &output,
            &limits,
            1_000_000,
            &vec!["assets/fonts/OFL.txt".into(); 129],
            1000,
            || false
        )
        .is_err()
    );
    assert!(!output.exists());
    fs::write(&output, b"keep").unwrap();
    assert!(
        capture_declared_inputs_with_extras(&scene, &output, &limits, 1_000_000, &[], 1000, || {
            false
        })
        .is_err()
    );
    assert_eq!(fs::read(output).unwrap(), b"keep");
}

#[cfg(unix)]
#[test]
fn extra_symlink_cannot_escape_project_root() {
    let f = Fixture::new();
    let outside = f.0.parent().unwrap().join(format!(
        "outside-extra-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&outside, b"external").unwrap();
    std::os::unix::fs::symlink(&outside, f.0.join("link.txt")).unwrap();
    let output = f.0.join("archive.rvepack");
    assert!(
        capture_declared_inputs_with_extras(
            &f.0.join("scene.json"),
            &output,
            &ResourceLimits::default(),
            1_000_000,
            &["link.txt".into()],
            1000,
            || false
        )
        .is_err()
    );
    assert!(!output.exists());
    fs::create_dir(f.0.join(".rve")).unwrap();
    fs::write(f.0.join(".rve/secret"), b"private").unwrap();
    std::os::unix::fs::symlink(f.0.join(".rve/secret"), f.0.join("internal-link.txt")).unwrap();
    assert!(
        capture_declared_inputs_with_extras(
            &f.0.join("scene.json"),
            &output,
            &ResourceLimits::default(),
            1_000_000,
            &["internal-link.txt".into()],
            1000,
            || false
        )
        .is_err()
    );
    assert!(!output.exists());
    fs::remove_file(outside).unwrap();
}

#[test]
fn v2_rejects_forged_extra_paths_and_wrong_version() {
    let f = Fixture::new();
    let archive = f.0.join("archive.rvepack");
    let limits = ResourceLimits::default();
    capture_declared_inputs_with_extras(
        &f.0.join("scene.json"),
        &archive,
        &limits,
        1_000_000,
        &["assets/fonts/OFL.txt".into()],
        1000,
        || false,
    )
    .unwrap();
    let original = fs::read(&archive).unwrap();
    let manifest_len = u64::from_le_bytes(original[8..16].try_into().unwrap()) as usize;
    let manifest: serde_json::Value =
        serde_json::from_slice(&original[16..16 + manifest_len]).unwrap();
    let payloads = &original[16 + manifest_len..];
    for version in 0..3 {
        let mut value = manifest.clone();
        match version {
            0 => {
                value["inputs"][0]["id"] = "../escape".into();
                value["inputs"][0]["path"] = "../escape".into();
            }
            1 => value["format_version"] = 1.into(),
            _ => value["inputs"][0]["role"] = "visual".into(),
        }
        let manifest = serde_json::to_vec(&value).unwrap();
        let mut forged = b"RVEDECL2".to_vec();
        forged.extend_from_slice(&(manifest.len() as u64).to_le_bytes());
        forged.extend_from_slice(&manifest);
        forged.extend_from_slice(payloads);
        fs::write(&archive, forged).unwrap();
        assert!(verify_declared_inputs(&archive, &limits, 1_000_000, || false).is_err());
    }
}

#[cfg(unix)]
#[test]
fn both_package_versions_reject_reserved_output_and_parent_alias() {
    let f = Fixture::new();
    let scene = f.0.join("scene.json");
    let limits = ResourceLimits::default();
    let hidden = f.0.join(".rve");
    fs::create_dir(&hidden).unwrap();
    let alias = f.0.join("alias");
    std::os::unix::fs::symlink(&hidden, &alias).unwrap();
    for parent in [&hidden, &alias] {
        let v1 = parent.join("one.rvepack");
        let v2 = parent.join("two.rvepack");
        assert!(
            rve_project::project_package::capture_declared_inputs(
                &scene,
                &v1,
                &limits,
                1_000_000,
                || false
            )
            .is_err()
        );
        assert!(
            capture_declared_inputs_with_extras(&scene, &v2, &limits, 1_000_000, &[], 100, || {
                false
            })
            .is_err()
        );
        assert!(!v1.exists() && !v2.exists());
    }
}
