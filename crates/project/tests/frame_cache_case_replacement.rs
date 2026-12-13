//! Replacement reservation must recognize filesystem aliases without extra eviction.
use rve_project::FrameCache;
use rve_render::Frame;
use std::{collections::BTreeSet, fs, time::SystemTime};

#[test]
fn case_alias_replacement_preserves_unrelated_cached_frame() {
    for mode in ["single", "batch", "protected", "mixed"] {
        for upper_first in [false, true] {
            check_case_replacement(mode, upper_first);
        }
    }
}

fn check_case_replacement(mode: &str, upper_first: bool) {
    let root = std::env::temp_dir().join(format!(
        "rve-case-replace-{mode}-{upper_first}-{}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let cache = FrameCache::new(&root, if mode == "mixed" { 3 * 64 } else { 2 * 64 }).unwrap();
    let original = Frame {
        width: 4,
        height: 1,
        rgba: vec![1; 16],
    };
    let replacement = Frame {
        width: 4,
        height: 1,
        rgba: vec![2; 16],
    };
    let sentinel = "0".repeat(64);
    let upper = "A".repeat(64);
    let lower = "a".repeat(64);
    let (existing, target) = if upper_first {
        (&upper, &lower)
    } else {
        (&lower, &upper)
    };
    let second = "1".repeat(64);
    cache.store(&sentinel, &original).unwrap();
    cache.store(existing, &original).unwrap();
    if mode == "mixed" {
        // Reserve an exact replacement alongside the differently spelled target.
        cache.store(&second, &original).unwrap();
    }
    let aliases = cache.load(target, 4, 1).unwrap().is_some();
    // Make the unrelated entry oldest, independently of timestamp resolution.
    fs::File::open(root.join(".rve/cache").join(format!("{sentinel}.rgba")))
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    match mode {
        "single" => cache.store(target, &replacement).unwrap(),
        "batch" => cache.store_batch(&[(target, &replacement)]).unwrap(),
        "mixed" => cache
            .store_batch(&[(target, &replacement), (&second, &replacement)])
            .unwrap(),
        _ => assert!(
            cache
                .store_batch_protecting(&[(target, &replacement)], &BTreeSet::new())
                .unwrap()
        ),
    }
    assert_eq!(
        cache.load(target, 4, 1).unwrap().unwrap().rgba,
        replacement.rgba
    );
    if aliases {
        // A differently spelled replacement occupies the same file, so no eviction is needed.
        assert!(
            cache.load(&sentinel, 4, 1).unwrap().is_some(),
            "{mode} evicted an unrelated frame"
        );
    } else {
        // Case-sensitive volumes hold two distinct keys and genuinely need room.
        assert!(cache.load(&sentinel, 4, 1).unwrap().is_none());
        assert_eq!(
            cache.load(existing, 4, 1).unwrap().unwrap().rgba,
            original.rgba
        );
    }
    if mode == "mixed" {
        assert_eq!(
            cache.load(&second, 4, 1).unwrap().unwrap().rgba,
            replacement.rgba
        );
    }
    fs::remove_dir_all(root).unwrap();
}
