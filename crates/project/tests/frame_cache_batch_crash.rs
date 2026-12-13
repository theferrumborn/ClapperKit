//! Real process loss while a batch publishes independently verified cache frames.
#![cfg(unix)]

use rve_project::FrameCache;
use rve_render::Frame;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const COUNT: usize = 32;
const WIDTH: u32 = 512;
const HEIGHT: u32 = 512;
const RECORD_BYTES: u64 = WIDTH as u64 * HEIGHT as u64 * 4 + 48;
const BUDGET: u64 = RECORD_BYTES * COUNT as u64;

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        // A failed assertion must not leave a writer process running after the test.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn key(index: usize) -> String {
    format!("{index:064x}")
}

fn frame(index: usize) -> Frame {
    Frame {
        width: WIDTH,
        height: HEIGHT,
        rgba: vec![index as u8; (WIDTH * HEIGHT * 4) as usize],
    }
}

fn payload_path(root: &Path, index: usize) -> PathBuf {
    root.join(".rve/cache").join(format!("{}.rgba", key(index)))
}

fn stages(root: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<_> = fs::read_dir(root.join(".rve/cache/.staging"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".rve-cache-frame-")
        })
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    entries
}

#[test]
#[ignore = "helper subprocess is invoked by the real process-loss test"]
fn batch_writer_child() {
    let root = PathBuf::from(std::env::var_os("RVE_BATCH_CRASH_ROOT").unwrap());
    let cache = FrameCache::new(&root, BUDGET).unwrap();
    let names: Vec<_> = (0..COUNT).map(key).collect();
    let frames: Vec<_> = (0..COUNT).map(frame).collect();
    let entries: Vec<_> = names
        .iter()
        .zip(&frames)
        .map(|(name, frame)| (name.as_str(), frame))
        .collect();
    // The parent only begins observing after memory and cache setup are complete.
    fs::write(root.join("ready"), b"ready").unwrap();
    cache.store_batch(&entries).unwrap();
}

#[test]
fn killed_batch_writer_leaves_verified_prefix_and_allows_full_retry() {
    let scratch = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    fs::create_dir_all(&scratch).unwrap();
    let root = scratch.join(format!("batch-process-crash-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let cache = FrameCache::new(&root, BUDGET).unwrap();
    let mut child = ChildGuard(
        Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "batch_writer_child", "--nocapture"])
            .env("RVE_BATCH_CRASH_ROOT", &root)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while !root.join("ready").exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "child exited before ready"
        );
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "child readiness timed out"
        );
        thread::yield_now();
    }
    // Observe the first atomic rename, then send a real SIGKILL during the batch.
    let start = Instant::now();
    while !payload_path(&root, 0).exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "batch finished before observation"
        );
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "first publication timed out"
        );
        thread::yield_now();
    }
    // Observe the next temporary file to exercise loss inside atomic publication.
    let owned_stage = stages(&root)
        .into_iter()
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&format!(".rve-cache-frame-{}-", child.0.id()))
        })
        .expect("writer must have one marked cache stage");
    while !owned_stage.join("payload.rgba").exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "writer finished before partial observation"
        );
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "partial publication timed out"
        );
        thread::yield_now();
    }
    child.0.kill().unwrap();
    let status = child.0.wait().unwrap();
    assert!(!status.success(), "writer unexpectedly exited successfully");
    let published = (0..COUNT)
        .take_while(|index| payload_path(&root, *index).exists())
        .count();
    assert!(
        (1..COUNT).contains(&published),
        "expected a partial prefix, got {published}"
    );
    assert!((published..COUNT).all(|index| !payload_path(&root, index).exists()));
    let stages_after_kill = stages(&root);
    assert!(
        stages_after_kill.contains(&owned_stage),
        "dead writer stage must remain visible for recovery"
    );
    // All visible records must pass the real header, dimension and payload-hash checks.
    for index in 0..published {
        assert_eq!(
            cache
                .load(&key(index), WIDTH, HEIGHT)
                .unwrap()
                .unwrap()
                .rgba,
            frame(index).rgba
        );
    }
    let bytes: u64 = fs::read_dir(root.join(".rve/cache"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "rgba"))
        .map(|entry| entry.metadata().unwrap().len())
        .sum();
    assert!(bytes <= BUDGET);
    // Retrying with the same keys proves process death released the cooperative writer lock.
    let names: Vec<_> = (0..COUNT).map(key).collect();
    let frames: Vec<_> = (0..COUNT).map(frame).collect();
    let entries: Vec<_> = names
        .iter()
        .zip(&frames)
        .map(|(name, frame)| (name.as_str(), frame))
        .collect();
    cache.store_batch(&entries).unwrap();
    let stages_after_retry = stages(&root);
    // A later writer recovers the proven dead owner's marked private stage.
    assert!(!stages_after_retry.contains(&owned_stage));
    println!(
        "cache stages after SIGKILL: {stages_after_kill:?}; after retry: {stages_after_retry:?}"
    );
    for (index, expected) in frames.iter().enumerate() {
        assert_eq!(
            cache
                .load(&key(index), WIDTH, HEIGHT)
                .unwrap()
                .unwrap()
                .rgba,
            expected.rgba
        );
    }
    fs::remove_dir_all(root).unwrap();
}
