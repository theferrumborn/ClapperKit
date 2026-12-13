use std::{
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("asset resource limit: {0}")]
    Limit(String),
    #[error("unsupported image asset: {0}")]
    Unsupported(String),
    #[error("invalid image asset: {0}")]
    Invalid(String),
    #[error("asset IO: {0}")]
    Io(#[from] std::io::Error),
    #[error("image asset allocation failed")]
    Allocation,
}

fn validate_relative_asset(relative: &Path) -> Result<(), AssetError> {
    // Reject platform-ambiguous paths before filesystem access; containment is component-based.
    let text = relative
        .to_str()
        .ok_or_else(|| AssetError::Invalid("asset path must be UTF-8".into()))?;
    if text.is_empty()
        || text.contains(['\\', ':', '\0'])
        || text
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(AssetError::Invalid(
            "a normal project-relative asset path is required".into(),
        ));
    }
    Ok(())
}

pub fn resolve_project_asset(root: &Path, relative: &Path) -> Result<PathBuf, AssetError> {
    validate_relative_asset(relative)?;
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(AssetError::Invalid(
            "project root is not a directory".into(),
        ));
    }
    let path = root.join(relative).canonicalize()?;
    if !path.starts_with(&root) {
        return Err(AssetError::Invalid(
            "asset escapes canonical project root".into(),
        ));
    }
    if !path.metadata()?.is_file() {
        return Err(AssetError::Invalid("asset must be a regular file".into()));
    }
    Ok(path)
}

/// Open an admitted regular asset; Unix traversal is anchored to an opened root.
pub fn open_project_asset(root: &Path, relative: &Path) -> Result<File, AssetError> {
    open_project_asset_after_resolve(root, relative, |_| {})
}

#[cfg(unix)]
fn directory_open_flags() -> nix::fcntl::OFlag {
    use nix::fcntl::OFlag;
    let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    // Traversing a known asset needs directory search permission, not listing
    // permission. Keep descriptor anchoring without adding a read requirement.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let access = OFlag::O_PATH;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos"
    ))]
    let access = OFlag::O_SEARCH;
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos"
    )))]
    let access = OFlag::O_RDONLY;
    flags | access
}

fn open_project_asset_after_resolve(
    root: &Path,
    relative: &Path,
    after_resolve: impl FnOnce(&Path),
) -> Result<File, AssetError> {
    // Preserve lexical rejection before opening the ambient root grant.
    validate_relative_asset(relative)?;
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(AssetError::Invalid(
            "project root is not a directory".into(),
        ));
    }
    #[cfg(unix)]
    let directory = {
        use nix::{fcntl::open, sys::stat::Mode};
        // Pin the granted root before resolving the asset. Subsequent opens
        // do not follow replaced path components or a replacement root name.
        File::from(
            open(&root, directory_open_flags(), Mode::empty())
                .map_err(|error| std::io::Error::from_raw_os_error(error as i32))?,
        )
    };
    let path = resolve_project_asset(&root, relative)?;
    after_resolve(&path);
    #[cfg(unix)]
    let file = {
        use nix::{
            fcntl::{OFlag, openat},
            sys::stat::Mode,
        };
        let relative = path
            .strip_prefix(&root)
            .map_err(|_| AssetError::Invalid("resolved asset escapes opened root".into()))?;
        let mut components = relative.components().peekable();
        let mut directory = directory;
        loop {
            let Some(Component::Normal(name)) = components.next() else {
                return Err(AssetError::Invalid(
                    "resolved asset needs normal path components".into(),
                ));
            };
            let final_component = components.peek().is_none();
            let mut flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
            if final_component {
                // A raced FIFO must not block before the regular-file check;
                // a substituted terminal must not become a controlling terminal.
                flags |= OFlag::O_NONBLOCK | OFlag::O_NOCTTY;
            } else {
                flags = directory_open_flags();
            }
            let opened = File::from(
                openat(&directory, name, flags, Mode::empty())
                    .map_err(|error| std::io::Error::from_raw_os_error(error as i32))?,
            );
            if final_component {
                break opened;
            }
            directory = opened;
        }
    };
    #[cfg(not(unix))]
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(AssetError::Invalid(
            "opened asset must be a regular file".into(),
        ));
    }
    Ok(file)
}

pub fn read_project_asset(root: &Path, relative: &Path, limit: u64) -> Result<Vec<u8>, AssetError> {
    // Metadata admission and bounded reads refer to the same admitted handle.
    let file = open_project_asset(root, relative)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(AssetError::Invalid(
            "opened asset must be a regular file".into(),
        ));
    }
    if metadata.len() > limit {
        return Err(AssetError::Limit("asset input byte budget exceeded".into()));
    }
    let mut reader = file.take(
        limit
            .checked_add(1)
            .ok_or_else(|| AssetError::Limit("read limit is too large".into()))?,
    );
    let mut bytes = Vec::new();
    let initial = usize::try_from(metadata.len()).map_err(|_| AssetError::Allocation)?;
    bytes
        .try_reserve_exact(initial)
        .map_err(|_| AssetError::Allocation)?;
    let mut buffer = [0_u8; 8192];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let length = bytes
            .len()
            .checked_add(count)
            .ok_or(AssetError::Allocation)?;
        if u64::try_from(length).map_err(|_| AssetError::Allocation)? > limit {
            return Err(AssetError::Limit(
                "asset grew beyond its read byte budget".into(),
            ));
        }
        bytes
            .try_reserve(count)
            .map_err(|_| AssetError::Allocation)?;
        bytes.extend_from_slice(&buffer[..count]);
    }
    Ok(bytes)
}

#[cfg(all(test, unix))]
mod race_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Sandbox(PathBuf);
    impl Sandbox {
        fn new() -> Self {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../.tmp")
                .join(format!(
                    "asset-open-race-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
            std::fs::create_dir_all(path.join("project/assets")).unwrap();
            std::fs::create_dir_all(path.join("outside")).unwrap();
            std::fs::write(path.join("project/assets/file"), b"inside").unwrap();
            std::fs::write(path.join("outside/file"), b"outside").unwrap();
            Self(path)
        }
        fn root(&self) -> PathBuf {
            self.0.join("project")
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn refuses_leaf_symlink_replacement_after_resolution() {
        let sandbox = Sandbox::new();
        let result =
            open_project_asset_after_resolve(&sandbox.root(), Path::new("assets/file"), |path| {
                std::fs::remove_file(path).unwrap();
                std::os::unix::fs::symlink(sandbox.0.join("outside/file"), path).unwrap();
            });
        assert!(result.is_err());
    }

    #[test]
    fn refuses_parent_symlink_replacement_after_resolution() {
        let sandbox = Sandbox::new();
        let result =
            open_project_asset_after_resolve(&sandbox.root(), Path::new("assets/file"), |_| {
                std::fs::rename(sandbox.root().join("assets"), sandbox.root().join("held"))
                    .unwrap();
                std::os::unix::fs::symlink(
                    sandbox.0.join("outside"),
                    sandbox.root().join("assets"),
                )
                .unwrap();
            });
        assert!(result.is_err());
    }

    #[test]
    fn root_name_replacement_does_not_retarget_opened_grant() {
        let sandbox = Sandbox::new();
        let mut file =
            open_project_asset_after_resolve(&sandbox.root(), Path::new("assets/file"), |_| {
                std::fs::rename(sandbox.root(), sandbox.0.join("held-root")).unwrap();
                std::os::unix::fs::symlink(sandbox.0.join("outside"), sandbox.root()).unwrap();
            })
            .unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"inside");
    }

    #[test]
    fn refuses_fifo_replacement_without_waiting_for_a_writer() {
        let sandbox = Sandbox::new();
        let result =
            open_project_asset_after_resolve(&sandbox.root(), Path::new("assets/file"), |path| {
                std::fs::remove_file(path).unwrap();
                nix::unistd::mkfifo(
                    path,
                    nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
                )
                .unwrap();
            });
        assert!(matches!(result, Err(AssetError::Invalid(_))));
    }
}
