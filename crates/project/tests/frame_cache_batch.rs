//! Batch reservation maintains cache limits and validates before publication.
use rve_project::FrameCache;
use rve_render::Frame;
use std::{
    collections::BTreeSet,
    fs,
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
};

fn root(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("rve-batch-{label}-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    path
}

#[test]
fn protected_batch_preserves_recovery_entries_and_fails_without_eviction() {
    let root = root("protected-batch");
    let cache = FrameCache::new(&root, 3 * 64).unwrap();
    let data = frame(4, 1);
    for n in 0..3 {
        cache.store(&key(n), &data).unwrap();
    }
    let protected: BTreeSet<_> = [key(0), key(1)].into_iter().collect();
    let new = frame(4, 2);
    // A feasible batch may evict an unrelated entry, but never an initial hint.
    assert!(
        cache
            .store_batch_protecting(&[(&key(3), &new)], &protected)
            .unwrap()
    );
    assert!(cache.load(&key(0), 4, 1).unwrap().is_some());
    assert!(cache.load(&key(1), 4, 1).unwrap().is_some());
    assert!(cache.load(&key(2), 4, 1).unwrap().is_none());
    // An infeasible reservation must not remove even the unprotected payload.
    assert!(
        !cache
            .store_batch_protecting(&[(&key(4), &new), (&key(5), &new)], &protected)
            .unwrap()
    );
    assert!(cache.load(&key(3), 4, 1).unwrap().is_some());
    assert!(cache.load(&key(4), 4, 1).unwrap().is_none());
    assert!(
        cache
            .store_batch_protecting(&[(&key(0), &new)], &protected)
            .is_err()
    );
    assert_eq!(cache.load(&key(0), 4, 1).unwrap().unwrap().rgba, data.rgba);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn protected_single_store_never_replaces_or_creates_protected_key() {
    let root = root("protected-single-target");
    let cache = FrameCache::new(&root, 3 * 64).unwrap();
    let original = frame(4, 1);
    let replacement = frame(4, 2);
    let present = key(0);
    let absent = key(1);
    let unprotected = key(2);
    cache.store(&present, &original).unwrap();
    cache.store(&unprotected, &original).unwrap();
    let mut protected: BTreeSet<_> = [present.clone(), absent.clone()].into_iter().collect();

    // Both existing and stale protected keys must reject a direct single-store target.
    assert!(
        cache
            .store_protecting(&present, &replacement, &protected)
            .is_err()
    );
    assert!(
        cache
            .store_protecting(&absent, &replacement, &protected)
            .is_err()
    );
    assert_eq!(
        cache.load(&present, 4, 1).unwrap().unwrap().rgba,
        original.rgba
    );
    assert!(cache.load(&absent, 4, 1).unwrap().is_none());
    assert_eq!(
        cache.load(&unprotected, 4, 1).unwrap().unwrap().rgba,
        original.rgba
    );

    // A key is writable again once the recovery caller removes the hint.
    protected.remove(&present);
    assert!(
        cache
            .store_protecting(&present, &replacement, &protected)
            .unwrap()
    );
    assert_eq!(
        cache.load(&present, 4, 1).unwrap().unwrap().rgba,
        replacement.rgba
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn protected_hex_case_aliases_are_never_replaced_or_evicted() {
    let root = root("protected-case-alias");
    let cache = FrameCache::new(&root, 2 * 64).unwrap();
    let original = frame(4, 1);
    let replacement = frame(4, 2);
    let lower = "a".repeat(64);
    let upper = "A".repeat(64);
    let unrelated = key(2);
    cache.store(&lower, &original).unwrap();
    cache.store(&unrelated, &original).unwrap();

    // Differently cased target spellings may address one file on the host volume.
    let protected_lower = BTreeSet::from([lower.clone()]);
    assert!(
        cache
            .store_protecting(&upper, &replacement, &protected_lower)
            .is_err()
    );
    assert!(
        cache
            .store_batch_protecting(&[(&upper, &replacement)], &protected_lower)
            .is_err()
    );
    assert_eq!(
        cache.load(&lower, 4, 1).unwrap().unwrap().rgba,
        original.rgba
    );

    // An uppercase hint must also protect an existing lowercase directory entry under pressure.
    let protected_upper = BTreeSet::from([upper]);
    assert!(
        cache
            .store_protecting(&key(3), &replacement, &protected_upper)
            .unwrap()
    );
    assert_eq!(
        cache.load(&lower, 4, 1).unwrap().unwrap().rgba,
        original.rgba
    );
    assert!(cache.load(&unrelated, 4, 1).unwrap().is_none());
    assert!(
        cache
            .store_batch_protecting(&[(&key(4), &replacement)], &protected_upper)
            .unwrap()
    );
    assert_eq!(
        cache.load(&lower, 4, 1).unwrap().unwrap().rgba,
        original.rgba
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn batch_rejects_case_alias_targets_before_publishing() {
    let root = root("case-alias-targets");
    let cache = FrameCache::new(&root, 3 * 64).unwrap();
    let original = frame(4, 1);
    let replacement = frame(4, 2);
    let lower = "a".repeat(64);
    let upper = "A".repeat(64);
    let sentinel = key(3);
    cache.store(&sentinel, &original).unwrap();

    // Different spellings can name one payload on a case-insensitive filesystem.
    assert!(
        cache
            .store_batch(&[(&lower, &original), (&upper, &replacement)])
            .is_err()
    );
    assert!(
        cache
            .store_batch(&[(&upper, &original), (&lower, &replacement)])
            .is_err()
    );
    assert!(
        cache
            .store_batch_protecting(
                &[(&lower, &original), (&upper, &replacement)],
                &BTreeSet::new()
            )
            .is_err()
    );
    assert!(cache.load(&lower, 4, 1).unwrap().is_none());
    assert!(cache.load(&upper, 4, 1).unwrap().is_none());
    assert_eq!(
        cache.load(&sentinel, 4, 1).unwrap().unwrap().rgba,
        original.rgba
    );
    fs::remove_dir_all(root).unwrap();
}
fn frame(width: u32, byte: u8) -> Frame {
    Frame {
        width,
        height: 1,
        rgba: vec![byte; width as usize * 4],
    }
}
fn key(n: usize) -> String {
    format!("{n:064x}")
}

#[test]
fn batch_validates_first_and_preserves_budget_under_replacement_pressure() {
    let root = root("reservation");
    let cache = FrameCache::new(&root, 3 * 64).unwrap();
    let original = frame(4, 1);
    for n in 0..3 {
        cache.store(&key(n), &original).unwrap();
    }
    let replacement = frame(2, 2);
    let new = frame(4, 3);
    // Reserving the ordered prefix peak keeps quota valid after each publication.
    cache
        .store_batch(&[(&key(0), &replacement), (&key(3), &new)])
        .unwrap();
    assert_eq!(
        cache.load(&key(0), 2, 1).unwrap().unwrap().rgba,
        replacement.rgba
    );
    assert_eq!(cache.load(&key(3), 4, 1).unwrap().unwrap().rgba, new.rgba);
    let cache_dir = root.join(".rve/cache");
    let payload_bytes: u64 = fs::read_dir(cache_dir)
        .unwrap()
        .map(Result::unwrap)
        .filter(|e| e.path().extension().is_some_and(|x| x == "rgba"))
        .map(|e| e.metadata().unwrap().len())
        .sum();
    assert!(payload_bytes <= 3 * 64);
    let invalid = frame(3, 4);
    // Duplicate keys and malformed frames cannot publish a partial batch.
    assert!(
        cache
            .store_batch(&[(&key(9), &new), (&key(9), &invalid)])
            .is_err()
    );
    assert!(cache.load(&key(9), 4, 1).unwrap().is_none());
    let malformed = Frame {
        width: 4,
        height: 1,
        rgba: vec![0; 3],
    };
    assert!(
        cache
            .store_batch(&[(&key(9), &new), (&key(10), &malformed)])
            .is_err()
    );
    assert!(cache.load(&key(9), 4, 1).unwrap().is_none());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_batches_respect_shared_writer_quota() {
    let root = root("concurrent");
    let barrier = Arc::new(Barrier::new(2));
    let mut workers = Vec::new();
    for worker in 0..2 {
        let path = root.clone();
        let barrier = barrier.clone();
        workers.push(thread::spawn(move || {
            let cache = FrameCache::new(&path, 16 * 64).unwrap();
            let data = frame(4, worker as u8);
            let names: Vec<_> = (0..16).map(|i| key(worker * 16 + i)).collect();
            let batch: Vec<_> = names.iter().map(|name| (name.as_str(), &data)).collect();
            barrier.wait();
            cache.store_batch(&batch).unwrap();
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    let entries: Vec<_> = fs::read_dir(root.join(".rve/cache"))
        .unwrap()
        .map(Result::unwrap)
        .filter(|e| e.path().extension().is_some_and(|x| x == "rgba"))
        .collect();
    assert_eq!(entries.len(), 16);
    assert_eq!(
        entries
            .iter()
            .map(|e| e.metadata().unwrap().len())
            .sum::<u64>(),
        16 * 64
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn shrinking_then_growing_replacements_preserve_the_prefix_quota() {
    let root = root("mixed-sizes");
    let cache = FrameCache::new(&root, 128).unwrap();
    let old = frame(4, 1); // 64 bytes including header.
    cache.store(&key(1), &old).unwrap();
    cache.store(&key(2), &old).unwrap();
    let smaller = frame(1, 2); // 52 bytes.
    let larger = frame(6, 3); // 72 bytes.
    // Per-entry max(old,new) totals 136, but the ordered prefix peak is 128.
    cache
        .store_batch(&[(&key(1), &smaller), (&key(2), &larger)])
        .unwrap();
    assert_eq!(
        cache.load(&key(1), 1, 1).unwrap().unwrap().rgba,
        smaller.rgba
    );
    assert_eq!(
        cache.load(&key(2), 6, 1).unwrap().unwrap().rgba,
        larger.rgba
    );
    cache.store(&key(1), &old).unwrap();
    cache.store(&key(2), &old).unwrap();
    // The reverse order has a 136-byte prefix. Existing serial reservation
    // may evict a not-yet-published replacement and still produces both frames.
    cache
        .store_batch(&[(&key(2), &larger), (&key(1), &smaller)])
        .unwrap();
    assert_eq!(
        cache.load(&key(1), 1, 1).unwrap().unwrap().rgba,
        smaller.rgba
    );
    assert_eq!(
        cache.load(&key(2), 6, 1).unwrap().unwrap().rgba,
        larger.rgba
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn batch_rejects_unsafe_existing_payload_before_publication() {
    use std::os::unix::fs::symlink;
    let root = root("symlink");
    let cache = FrameCache::new(&root, 1024).unwrap();
    symlink(
        root.join("missing"),
        root.join(".rve/cache").join(format!("{}.rgba", key(1))),
    )
    .unwrap();
    assert!(cache.store_batch(&[(&key(2), &frame(4, 2))]).is_err());
    assert!(cache.load(&key(2), 4, 1).unwrap().is_none());
    fs::remove_dir_all(root).unwrap();
}
