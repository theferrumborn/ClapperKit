use rve_graphics::{AssetError, read_project_asset, resolve_project_asset};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        // Tests keep all mutable fixtures on the same project SSD, including cleanup.
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "asset-paths-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(root.join("project/assets")).unwrap();
        std::fs::write(root.join("project/assets/picture.png"), b"original bytes").unwrap();
        std::fs::write(root.join("outside.png"), b"outside bytes").unwrap();
        Self(root)
    }
    fn project(&self) -> PathBuf {
        self.0.join("project")
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn relative_regular_file_resolution_and_same_open_file_read_budgets() {
    let sandbox = Sandbox::new();
    let root = sandbox.project();
    let relative = Path::new("assets/picture.png");
    assert_eq!(
        resolve_project_asset(&root, relative).unwrap(),
        root.join(relative).canonicalize().unwrap()
    );
    let bytes = read_project_asset(&root, relative, 14).unwrap();
    assert_eq!(bytes, b"original bytes");
    assert!(matches!(
        read_project_asset(&root, relative, 13),
        Err(AssetError::Limit(_))
    ));
    std::fs::write(root.join(relative), b"new").unwrap();
    assert_eq!(bytes, b"original bytes");
    assert_eq!(read_project_asset(&root, relative, 3).unwrap(), b"new");
    std::fs::write(root.join("empty.png"), []).unwrap();
    assert!(
        read_project_asset(&root, Path::new("empty.png"), 0)
            .unwrap()
            .is_empty()
    );
    assert!(read_project_asset(&root, Path::new("assets"), 100).is_err());
    assert!(read_project_asset(&root, Path::new("missing.png"), 100).is_err());
}

#[test]
fn rejects_lexical_traversal_absolute_and_portability_ambiguous_paths() {
    let sandbox = Sandbox::new();
    let root = sandbox.project();
    // Invalid relative syntax is rejected before even opening the root grant.
    assert!(matches!(
        read_project_asset(&root.join("missing-root"), Path::new("../outside.png"), 100),
        Err(AssetError::Invalid(_))
    ));
    for path in [
        "",
        ".",
        "..",
        "../outside.png",
        "assets/../../outside.png",
        "/etc/passwd",
        "./assets/picture.png",
        "assets/./picture.png",
        "assets//picture.png",
        r"C:\outside.png",
        r"assets\picture.png",
        "file:picture.png",
    ] {
        assert!(
            matches!(
                resolve_project_asset(&root, Path::new(path)),
                Err(AssetError::Invalid(_))
            ),
            "{path}"
        );
    }
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_outside_root_but_allows_resolved_internal_files() {
    let sandbox = Sandbox::new();
    let root = sandbox.project();
    std::os::unix::fs::symlink(sandbox.0.join("outside.png"), root.join("escape.png")).unwrap();
    std::os::unix::fs::symlink(root.join("assets/picture.png"), root.join("inside.png")).unwrap();
    assert!(matches!(
        read_project_asset(&root, Path::new("escape.png"), 100),
        Err(AssetError::Invalid(_))
    ));
    assert_eq!(
        read_project_asset(&root, Path::new("inside.png"), 100).unwrap(),
        b"original bytes"
    );
    std::os::unix::fs::symlink(&sandbox.0, root.join("escape-dir")).unwrap();
    assert!(resolve_project_asset(&root, Path::new("escape-dir/outside.png")).is_err());
}

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos",
    target_os = "watchos",
    target_os = "visionos"
))]
#[test]
fn readable_asset_needs_search_but_not_directory_listing_permission() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let root = sandbox.project();
    let assets = root.join("assets");
    // A known file can be read through search-only directories without listing them.
    std::fs::set_permissions(&assets, std::fs::Permissions::from_mode(0o111)).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o111)).unwrap();
    let ordinary = std::fs::read(assets.join("picture.png"));
    let admitted = read_project_asset(&root, Path::new("assets/picture.png"), 100);
    // Restore permissions before asserting so the fixture can always be cleaned up.
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&assets, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(ordinary.unwrap(), b"original bytes");
    assert_eq!(admitted.unwrap(), b"original bytes");
}
