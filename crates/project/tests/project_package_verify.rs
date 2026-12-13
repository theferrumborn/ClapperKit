//! Verify real archive bytes and reject independently mutated payloads and manifests.

use rve_project::project_package::{capture_declared_inputs, verify_declared_inputs};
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
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "package-verify-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("image.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#,
        )
        .unwrap();
        fs::write(path.join("scene.json"), br#"{"schema_version":3,"name":"verify","width":32,"height":32,"fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,1],"fonts":[],"assets":[{"id":"image","path":"image.svg","kind":"svg"}],"layers":[]}"#).unwrap();
        capture_declared_inputs(
            &path.join("scene.json"),
            &path.join("valid.pack"),
            &ResourceLimits::default(),
            1_000_000,
            || false,
        )
        .unwrap();
        Self(path)
    }
    fn verify(&self, bytes: &[u8]) -> bool {
        let path = self.0.join("test.pack");
        fs::write(&path, bytes).unwrap();
        verify_declared_inputs(&path, &ResourceLimits::default(), 1_000_000, || false).is_ok()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn replace_manifest(bytes: &[u8], change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let size = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
    let mut manifest: serde_json::Value = serde_json::from_slice(&bytes[16..16 + size]).unwrap();
    change(&mut manifest);
    let manifest = serde_json::to_vec(&manifest).unwrap();
    let mut result = bytes[..8].to_vec();
    result.extend_from_slice(&(manifest.len() as u64).to_le_bytes());
    result.extend_from_slice(&manifest);
    result.extend_from_slice(&bytes[16 + size..]);
    result
}

#[test]
fn verifies_real_package_and_rejects_payload_corruption_or_size_changes() {
    let f = Fixture::new();
    let bytes = fs::read(f.0.join("valid.pack")).unwrap();
    let report = verify_declared_inputs(
        &f.0.join("valid.pack"),
        &ResourceLimits::default(),
        bytes.len() as u64,
        || false,
    )
    .unwrap();
    assert_eq!(report.bytes, bytes.len() as u64);
    assert_eq!(report.inputs, 1);
    assert_eq!(report.scope, "declared-input-stream-consistency-v1");
    assert!(
        verify_declared_inputs(
            &f.0.join("valid.pack"),
            &ResourceLimits::default(),
            bytes.len() as u64 - 1,
            || false
        )
        .is_err()
    );
    let checks = std::cell::Cell::new(0);
    // The third checkpoint is reached while verifying the first input payload.
    assert!(matches!(
        verify_declared_inputs(
            &f.0.join("valid.pack"),
            &ResourceLimits::default(),
            u64::MAX,
            || {
                checks.set(checks.get() + 1);
                checks.get() == 3
            },
        ),
        Err(rve_project::ProjectError::Cancelled)
    ));
    assert!(
        verify_declared_inputs(
            &f.0.join("valid.pack"),
            &ResourceLimits::default(),
            u64::MAX,
            || true
        )
        .is_err()
    );
    let mut tampered = bytes.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert!(!f.verify(&tampered));
    assert!(!f.verify(&bytes[..bytes.len() - 1]));
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(!f.verify(&longer));
}

#[test]
fn rejects_manifest_forgery_and_scene_mismatch_even_when_json_is_valid() {
    let f = Fixture::new();
    let bytes = fs::read(f.0.join("valid.pack")).unwrap();
    for changed in [
        replace_manifest(&bytes, |m| m["inputs"][0]["path"] = "../outside.svg".into()),
        replace_manifest(&bytes, |m| m["inputs"][0]["id"] = "other".into()),
        replace_manifest(&bytes, |m| m["inputs"][0]["role"] = "audio".into()),
        replace_manifest(&bytes, |m| m["scene_blake3"] = "0".repeat(64).into()),
        replace_manifest(&bytes, |m| m["unexpected"] = true.into()),
        replace_manifest(&bytes, |m| m["inputs"] = serde_json::json!([])),
    ] {
        assert!(!f.verify(&changed));
    }
}

#[test]
fn verifies_all_three_input_roles_and_rejects_duplicate_or_reordered_entries() {
    let f = Fixture::new();
    fs::write(
        f.0.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    // One-second mono PCM16 input at 1000 Hz.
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
    wav.extend_from_slice(&[0u8; 2000]);
    fs::write(f.0.join("sound.wav"), wav).unwrap();
    fs::write(f.0.join("all.json"), br#"{"schema_version":3,"name":"all roles","width":32,"height":32,"fps":{"numerator":10,"denominator":1},"duration_frames":10,"background":[0,0,0,1],"fonts":[{"id":"font","path":"font.ttf","family":"Noto Sans"}],"assets":[{"id":"visual","path":"image.svg","kind":"svg"}],"audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"sound","path":"sound.wav"}],"tracks":[]},"layers":[]}"#).unwrap();
    let all = f.0.join("all.pack");
    capture_declared_inputs(
        &f.0.join("all.json"),
        &all,
        &ResourceLimits::default(),
        5_000_000,
        || false,
    )
    .unwrap();
    let report =
        verify_declared_inputs(&all, &ResourceLimits::default(), 5_000_000, || false).unwrap();
    assert_eq!(report.inputs, 3);
    let bytes = fs::read(all).unwrap();
    let reordered = replace_manifest(&bytes, |m| m["inputs"].as_array_mut().unwrap().reverse());
    let duplicate = replace_manifest(&bytes, |m| {
        let entries = m["inputs"].as_array_mut().unwrap();
        let original_length = entries[1]["bytes"].clone();
        entries[1] = entries[0].clone();
        entries[1]["bytes"] = original_length;
    });
    // Fixture helper's budget must accommodate the embedded font.
    for invalid in [reordered, duplicate] {
        let path = f.0.join("forged.pack");
        fs::write(&path, invalid).unwrap();
        assert!(
            verify_declared_inputs(&path, &ResourceLimits::default(), 5_000_000, || false).is_err()
        );
    }
}

#[test]
fn duplicate_json_fields_are_rejected() {
    let f = Fixture::new();
    let bytes = fs::read(f.0.join("valid.pack")).unwrap();
    let length = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
    let text = std::str::from_utf8(&bytes[16..16 + length]).unwrap();
    let forged = text.replacen(
        "\"format_version\":1",
        "\"format_version\":1,\"format_version\":1",
        1,
    );
    assert_ne!(forged, text);
    let mut result = bytes[..8].to_vec();
    result.extend_from_slice(&(forged.len() as u64).to_le_bytes());
    result.extend_from_slice(forged.as_bytes());
    result.extend_from_slice(&bytes[16 + length..]);
    assert!(!f.verify(&result));
}

#[cfg(unix)]
#[test]
fn final_symlink_is_rejected() {
    let f = Fixture::new();
    std::os::unix::fs::symlink(f.0.join("valid.pack"), f.0.join("link.pack")).unwrap();
    assert!(
        verify_declared_inputs(
            &f.0.join("link.pack"),
            &ResourceLimits::default(),
            1_000_000,
            || false
        )
        .is_err()
    );
}

#[test]
fn rejects_manifest_lengths_inconsistent_with_file_before_manifest_read() {
    let f = Fixture::new();
    let path = f.0.join("short.pack");
    for length in [4 * 1024 * 1024u64, u64::MAX] {
        let mut header = b"RVEDECL1".to_vec();
        header.extend_from_slice(&length.to_le_bytes());
        fs::write(&path, header).unwrap();
        let error =
            verify_declared_inputs(&path, &ResourceLimits::default(), 16, || false).unwrap_err();
        assert!(error.to_string().contains("manifest length"));
    }
}
