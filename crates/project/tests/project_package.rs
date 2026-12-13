//! Real package bytes, quotas and no-replace publication for declared inputs.
use rve_project::project_package::capture_declared_inputs;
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
                "package-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("font.ttf"),
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
        )
        .unwrap();
        fs::write(
            root.join("picture.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#,
        )
        .unwrap();
        // A compact valid PCM16 WAV with 1000 mono samples at 1000 Hz.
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
        fs::write(root.join("sound.wav"), wav).unwrap();
        fs::write(root.join("scene.json"), br#"{"schema_version":3,"name":"package","width":32,"height":32,"fps":{"numerator":10,"denominator":1},"duration_frames":10,"background":[0,0,0,1],"fonts":[{"id":"font","path":"font.ttf","family":"Noto Sans"}],"assets":[{"id":"visual","path":"picture.svg","kind":"svg"}],"audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"sound","path":"sound.wav"}],"tracks":[]},"layers":[]}"#).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn declared_archive_is_deterministic_and_each_payload_matches_its_manifest() {
    let f = Fixture::new();
    let scene = f.0.join("scene.json");
    let first = f.0.join("one.rvepack");
    let second = f.0.join("two.rvepack");
    let limits = ResourceLimits::default();
    let size = capture_declared_inputs(&scene, &first, &limits, 5_000_000, || false).unwrap();
    assert_eq!(size, fs::metadata(&first).unwrap().len());
    capture_declared_inputs(&scene, &second, &limits, 5_000_000, || false).unwrap();
    let bytes = fs::read(&first).unwrap();
    assert_eq!(bytes, fs::read(&second).unwrap());
    assert_eq!(&bytes[..8], b"RVEDECL1");
    let length = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes[16..16 + length]).unwrap();
    let mut offset = 16 + length;
    let length = manifest["scene_bytes"].as_u64().unwrap() as usize;
    let scene_payload = &bytes[offset..offset + length];
    offset += length;
    assert_eq!(scene_payload, fs::read(&scene).unwrap());
    assert_eq!(
        manifest["scene_blake3"],
        blake3::hash(scene_payload).to_hex().to_string()
    );
    for entry in manifest["inputs"].as_array().unwrap() {
        let length = entry["bytes"].as_u64().unwrap() as usize;
        let payload = &bytes[offset..offset + length];
        offset += length;
        assert_eq!(
            payload,
            fs::read(f.0.join(entry["path"].as_str().unwrap())).unwrap()
        );
        assert_eq!(entry["blake3"], blake3::hash(payload).to_hex().to_string());
    }
    assert_eq!(offset, bytes.len());
}

#[test]
fn budget_cancellation_and_existing_or_aliased_destinations_do_not_publish() {
    let f = Fixture::new();
    let scene = f.0.join("scene.json");
    let original = fs::read(&scene).unwrap();
    let destination = f.0.join("out.rvepack");
    let limits = ResourceLimits::default();
    let reserved = f.0.join(".rve-staging.lock");
    assert!(capture_declared_inputs(&scene, &reserved, &limits, 5_000_000, || false).is_err());
    assert!(!reserved.exists());
    assert!(capture_declared_inputs(&scene, &destination, &limits, 100, || false).is_err());
    assert!(!destination.exists());
    let checks = std::cell::Cell::new(0);
    assert!(
        capture_declared_inputs(&scene, &destination, &limits, 5_000_000, || {
            checks.set(checks.get() + 1);
            checks.get() == 4
        })
        .is_err()
    );
    assert!(!destination.exists());
    assert!(capture_declared_inputs(&scene, &scene, &limits, 5_000_000, || false).is_err());
    assert_eq!(original, fs::read(&scene).unwrap());
    fs::write(&destination, b"keep").unwrap();
    assert!(capture_declared_inputs(&scene, &destination, &limits, 5_000_000, || false).is_err());
    assert_eq!(fs::read(&destination).unwrap(), b"keep");
}

#[test]
fn cancellation_at_last_checkpoint_does_not_publish() {
    let f = Fixture::new();
    let scene = f.0.join("scene.json");
    let limits = ResourceLimits::default();
    let checks = std::cell::Cell::new(0);
    capture_declared_inputs(
        &scene,
        &f.0.join("baseline.rvepack"),
        &limits,
        5_000_000,
        || {
            checks.set(checks.get() + 1);
            false
        },
    )
    .unwrap();
    let last = checks.get();
    assert!(last > 1);
    checks.set(0);
    let output = f.0.join("cancelled.rvepack");
    // The last callback runs after file synchronization and before publishing the link.
    assert!(
        capture_declared_inputs(&scene, &output, &limits, 5_000_000, || {
            checks.set(checks.get() + 1);
            checks.get() == last
        })
        .is_err()
    );
    assert_eq!(checks.get(), last);
    assert!(!output.exists());
}
