//! Cooperative, nonblocking lease for mutations of scenes in a project directory.
//!
//! A lease only serializes participating writers. External edits, lock-file replacement
//! by the project owner, and parent-directory renames remain outside its guarantee.
//! A bounded in-process registry uses the parent directory's device and inode identity;
//! independent projects do not block each other. The recipe-store lock is separate.

use crate::ProjectError;
use std::path::Path;

#[cfg(unix)]
mod unix {
    use super::*;
    use nix::{
        errno::Errno,
        fcntl::{OFlag, open, openat},
        sys::stat::{Mode, mkdirat},
    };
    use std::{
        collections::HashSet,
        fs::{self, File, TryLockError},
        os::fd::OwnedFd,
        os::unix::fs::MetadataExt,
        sync::{LazyLock, Mutex},
        time::Duration,
    };

    // Some platforms' advisory file locks do not serialize sibling threads.
    const MAX_ACTIVE_PARENTS: usize = 1024;
    static ACTIVE_PARENTS: LazyLock<Mutex<HashSet<(u64, u64)>>> =
        LazyLock::new(|| Mutex::new(HashSet::new()));

    fn verify_writer_directories(
        parent: &Path,
        directory: &File,
        internal: &File,
    ) -> Result<(), ProjectError> {
        let root = directory.metadata()?;
        let root_path = fs::symlink_metadata(parent)?;
        if !root_path.is_dir()
            || root.nlink() == 0
            || (root.dev(), root.ino()) != (root_path.dev(), root_path.ino())
        {
            return Err(ProjectError::Invalid(
                "scene writer project directory changed".into(),
            ));
        }
        let original = internal.metadata()?;
        let current = File::from(
            openat(
                directory,
                ".rve",
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| ProjectError::Io(error.into()))?,
        );
        let current = current.metadata()?;
        if original.nlink() == 0
            || (original.dev(), original.ino()) != (current.dev(), current.ino())
        {
            return Err(ProjectError::Invalid(
                "scene writer internal directory changed".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn open_writer_lock(
        parent: &Path,
        directory: &File,
        internal: &File,
        mut attempt: impl FnMut() -> Result<OwnedFd, Errno>,
    ) -> Result<File, ProjectError> {
        // APFS may transiently return ENOENT while another process creates a cold lock name.
        const ATTEMPTS: usize = 6;
        for _ in 0..ATTEMPTS - 1 {
            match attempt() {
                Ok(file) => {
                    verify_writer_directories(parent, directory, internal)?;
                    return Ok(File::from(file));
                }
                Err(Errno::ENOENT) => {
                    verify_writer_directories(parent, directory, internal)?;
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => return Err(ProjectError::Io(error.into())),
            }
        }
        let file = attempt().map_err(|error| ProjectError::Io(error.into()))?;
        verify_writer_directories(parent, directory, internal)?;
        Ok(File::from(file))
    }

    struct ActiveParent((u64, u64));
    impl Drop for ActiveParent {
        fn drop(&mut self) {
            // An unwind in another caller must not permanently leak this reservation.
            let mut active = ACTIVE_PARENTS
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            active.remove(&self.0);
        }
    }

    /// Keeps both the OS advisory lock and the process guard alive until dropped.
    pub struct SceneWriterLease {
        // Drop the file before releasing the reservation, so a new thread cannot race unlock.
        _file: File,
        // Keep the directory alive, preventing identity reuse while the lease is held.
        _parent: File,
        _active_parent: ActiveParent,
    }

    impl SceneWriterLease {
        /// Acquire for an existing, trusted scene parent. `Ok(None)` means busy.
        ///
        /// A canonical parent binds independent engine roots to the same lock directory.
        /// This method creates `.rve` and its lock file as needed, without following a
        /// symlink for either component. It must never unlink the persistent lock name.
        pub fn try_acquire(scene_parent: &Path) -> Result<Option<Self>, ProjectError> {
            let parent = fs::canonicalize(scene_parent)?;
            let directory = File::from(
                open(
                    &parent,
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|error| ProjectError::Io(error.into()))?,
            );
            let metadata = directory.metadata()?;
            let identity = (metadata.dev(), metadata.ino());
            let active_parent = {
                let mut active = ACTIVE_PARENTS
                    .lock()
                    .map_err(|_| ProjectError::Invalid("scene writer registry poisoned".into()))?;
                if active.contains(&identity) {
                    return Ok(None);
                }
                if active.len() >= MAX_ACTIVE_PARENTS {
                    return Err(ProjectError::Invalid(
                        "scene writer registry capacity exceeded".into(),
                    ));
                }
                active.insert(identity);
                ActiveParent(identity)
            };
            // All child resolution is relative to the captured directory descriptor.
            match mkdirat(&directory, ".rve", Mode::from_bits_truncate(0o700)) {
                Ok(()) | Err(Errno::EEXIST) => {}
                Err(error) => return Err(ProjectError::Io(error.into())),
            }
            let internal = File::from(
                openat(
                    &directory,
                    ".rve",
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|error| ProjectError::Io(error.into()))?,
            );
            let file = open_writer_lock(&parent, &directory, &internal, || {
                openat(
                    &internal,
                    ".scene-write.lock",
                    OFlag::O_CREAT
                        | OFlag::O_RDWR
                        | OFlag::O_NOFOLLOW
                        | OFlag::O_CLOEXEC
                        | OFlag::O_NONBLOCK,
                    Mode::from_bits_truncate(0o600),
                )
            })?;
            if !file.metadata()?.is_file() {
                return Err(ProjectError::Invalid(
                    "scene writer lock is not a regular file".into(),
                ));
            }
            match file.try_lock() {
                Ok(()) => Ok(Some(Self {
                    _file: file,
                    _parent: directory,
                    _active_parent: active_parent,
                })),
                Err(TryLockError::WouldBlock) => Ok(None),
                Err(TryLockError::Error(error)) => Err(error.into()),
            }
        }
    }
}

#[cfg(unix)]
pub use unix::SceneWriterLease;

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        collections::HashSet,
        fs::{self, File, OpenOptions, TryLockError},
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        sync::{LazyLock, Mutex},
    };

    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const MAX_ACTIVE_PARENTS: usize = 1024;

    // The registry also serializes sibling handles if an OS lock is process-scoped.
    static ACTIVE_PARENTS: LazyLock<Mutex<HashSet<same_file::Handle>>> =
        LazyLock::new(|| Mutex::new(HashSet::new()));

    struct ActiveParent(same_file::Handle);

    impl Drop for ActiveParent {
        fn drop(&mut self) {
            let mut active = ACTIVE_PARENTS
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            active.remove(&self.0);
        }
    }

    /// A writer holds the directory and lock handles without delete sharing.
    pub struct SceneWriterLease {
        // Close the locked handle before releasing the in-process reservation.
        _file: File,
        _internal: File,
        _parent: File,
        _active_parent: ActiveParent,
    }

    fn open_directory(path: &Path) -> Result<File, ProjectError> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ProjectError::Invalid(
                "scene writer directory is not a regular directory".into(),
            ));
        }
        Ok(file)
    }

    impl SceneWriterLease {
        /// Acquire for an existing scene parent. None means another writer is active.
        pub fn try_acquire(scene_parent: &Path) -> Result<Option<Self>, ProjectError> {
            let parent = fs::canonicalize(scene_parent)?;
            let directory = open_directory(&parent)?;
            let identity = same_file::Handle::from_file(directory.try_clone()?)?;
            let reservation = same_file::Handle::from_file(directory.try_clone()?)?;
            let active_parent = {
                let mut active = ACTIVE_PARENTS
                    .lock()
                    .map_err(|_| ProjectError::Invalid("scene writer registry poisoned".into()))?;
                if active.contains(&identity) {
                    return Ok(None);
                }
                if active.len() >= MAX_ACTIVE_PARENTS {
                    return Err(ProjectError::Invalid(
                        "scene writer registry capacity exceeded".into(),
                    ));
                }
                active.insert(identity);
                ActiveParent(reservation)
            };
            let internal_path = parent.join(".rve");
            match fs::create_dir(&internal_path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            let internal = open_directory(&internal_path)?;
            let mut options = OpenOptions::new();
            options
                .read(true)
                .write(true)
                .create(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            let file = options.open(internal_path.join(".scene-write.lock"))?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            {
                return Err(ProjectError::Invalid(
                    "scene writer lock is not a regular file".into(),
                ));
            }
            match file.try_lock() {
                Ok(()) => Ok(Some(Self {
                    _file: file,
                    _internal: internal,
                    _parent: directory,
                    _active_parent: active_parent,
                })),
                Err(TryLockError::WouldBlock) => Ok(None),
                Err(TryLockError::Error(error)) => Err(error.into()),
            }
        }
    }
}

#[cfg(windows)]
pub use windows::SceneWriterLease;

/// This stronger lease is unavailable on other platforms.
#[cfg(not(any(unix, windows)))]
pub struct SceneWriterLease;

#[cfg(not(any(unix, windows)))]
impl SceneWriterLease {
    pub fn try_acquire(_scene_parent: &Path) -> Result<Option<Self>, ProjectError> {
        Err(ProjectError::Invalid(
            "scene writer lease is unavailable on this platform".into(),
        ))
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::SceneWriterLease;
    use std::{fs, path::PathBuf, process::Command, sync::atomic::Ordering};

    fn root() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rve-scene-writer-{}-{}",
            std::process::id(),
            crate::TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    #[ignore = "helper subprocess invoked by Windows lease test"]
    fn lease_subprocess() {
        let path = PathBuf::from(std::env::var_os("RVE_SCENE_LEASE_ROOT").unwrap());
        assert!(SceneWriterLease::try_acquire(&path).unwrap().is_none());
    }

    #[test]
    fn windows_lease_serializes_threads_and_processes_and_protects_lock_paths() {
        let root = root();
        let second = root.with_extension("other");
        fs::create_dir(&second).unwrap();
        let lease = SceneWriterLease::try_acquire(&root).unwrap().unwrap();
        assert!(
            SceneWriterLease::try_acquire(&root.join("."))
                .unwrap()
                .is_none()
        );
        let worker_root = root.clone();
        assert!(
            std::thread::spawn(move || SceneWriterLease::try_acquire(&worker_root)
                .unwrap()
                .is_none())
            .join()
            .unwrap()
        );
        let independent = SceneWriterLease::try_acquire(&second).unwrap().unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "scene_writer::windows_tests::lease_subprocess",
                "--ignored",
            ])
            .env("RVE_SCENE_LEASE_ROOT", &root)
            .status()
            .unwrap();
        assert!(child.success());
        // Windows sharing flags prevent path replacement while this lease remains active.
        assert!(fs::rename(root.join(".rve"), root.join("moved")).is_err());
        assert!(fs::rename(root.join(".rve/.scene-write.lock"), root.join(".rve/other")).is_err());
        drop(lease);
        assert!(SceneWriterLease::try_acquire(&root).unwrap().is_some());
        drop(independent);
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(second).unwrap();
    }

    #[test]
    fn windows_lease_rejects_a_directory_as_its_lock_file() {
        let root = root();
        fs::create_dir(root.join(".rve")).unwrap();
        fs::create_dir(root.join(".rve/.scene-write.lock")).unwrap();
        assert!(SceneWriterLease::try_acquire(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use nix::{
        errno::Errno,
        fcntl::{OFlag, openat},
        sys::stat::Mode,
    };
    use std::{
        fs,
        os::unix::fs::symlink,
        path::PathBuf,
        process::{Child, Command, Stdio},
        sync::{Arc, Barrier, atomic::Ordering},
        thread,
        time::{Duration, Instant},
    };

    fn root() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rve-scene-writer-{}-{}",
            std::process::id(),
            crate::TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn missing_cold_lock_is_retried_only_with_the_same_directories() {
        let root = root();
        fs::create_dir(root.join(".rve")).unwrap();
        let directory = fs::File::open(&root).unwrap();
        let internal = fs::File::open(root.join(".rve")).unwrap();
        let mut attempts = 0;
        let file = unix::open_writer_lock(&root, &directory, &internal, || {
            attempts += 1;
            if attempts == 1 {
                return Err(Errno::ENOENT);
            }
            openat(
                &internal,
                ".scene-write.lock",
                OFlag::O_CREAT | OFlag::O_RDWR | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
        })
        .unwrap();
        assert_eq!(attempts, 2);
        assert!(file.metadata().unwrap().is_file());
        drop(file);

        // A replaced directory must never authorize a retry through a detached descriptor.
        fs::rename(root.join(".rve"), root.join("previous-internal")).unwrap();
        fs::create_dir(root.join(".rve")).unwrap();
        let mut rejected_attempts = 0;
        assert!(
            unix::open_writer_lock(&root, &directory, &internal, || {
                rejected_attempts += 1;
                Err(Errno::ENOENT)
            })
            .is_err()
        );
        assert_eq!(rejected_attempts, 1);
        assert!(!root.join(".rve/.scene-write.lock").exists());
        drop(internal);
        drop(directory);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unrelated_lock_errors_are_not_retried() {
        let root = root();
        fs::create_dir(root.join(".rve")).unwrap();
        let directory = fs::File::open(&root).unwrap();
        let internal = fs::File::open(root.join(".rve")).unwrap();
        let mut attempts = 0;
        assert!(
            unix::open_writer_lock(&root, &directory, &internal, || {
                attempts += 1;
                Err(Errno::EACCES)
            })
            .is_err()
        );
        assert_eq!(attempts, 1);
        drop(internal);
        drop(directory);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_lock_retry_is_bounded_and_rejects_a_moved_root() {
        let root = root();
        fs::create_dir(root.join(".rve")).unwrap();
        let directory = fs::File::open(&root).unwrap();
        let internal = fs::File::open(root.join(".rve")).unwrap();
        let mut attempts = 0;
        assert!(
            unix::open_writer_lock(&root, &directory, &internal, || {
                attempts += 1;
                Err(Errno::ENOENT)
            })
            .is_err()
        );
        assert_eq!(attempts, 6);

        let moved = root.with_extension("moved");
        fs::rename(&root, &moved).unwrap();
        let mut moved_attempts = 0;
        assert!(
            unix::open_writer_lock(&root, &directory, &internal, || {
                moved_attempts += 1;
                Err(Errno::ENOENT)
            })
            .is_err()
        );
        assert_eq!(moved_attempts, 1);
        drop(internal);
        drop(directory);
        fs::remove_dir_all(moved).unwrap();
    }

    #[test]
    fn same_parent_is_busy_across_threads_but_other_projects_are_independent() {
        let first = root();
        let second = root();
        let acquired = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let thread_root = first.clone();
        let (entered, exited) = (acquired.clone(), release.clone());
        let worker = thread::spawn(move || {
            let lease = SceneWriterLease::try_acquire(&thread_root)
                .unwrap()
                .unwrap();
            entered.wait();
            exited.wait();
            drop(lease);
        });
        acquired.wait();
        assert!(SceneWriterLease::try_acquire(&first).unwrap().is_none());
        let independent = SceneWriterLease::try_acquire(&second).unwrap().unwrap();
        release.wait();
        worker.join().unwrap();
        assert!(SceneWriterLease::try_acquire(&first).unwrap().is_some());
        drop(independent);
        fs::remove_dir_all(first).unwrap();
        fs::remove_dir_all(second).unwrap();
    }

    #[test]
    fn canonical_parent_alias_cannot_bypass_thread_lease() {
        let root = root();
        let alias = root.with_extension("alias");
        symlink(&root, &alias).unwrap();
        let lease = SceneWriterLease::try_acquire(&root).unwrap().unwrap();
        assert!(SceneWriterLease::try_acquire(&alias).unwrap().is_none());
        drop(lease);
        assert!(SceneWriterLease::try_acquire(&alias).unwrap().is_some());
        fs::remove_file(alias).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn symlink_internal_directory_and_lock_are_rejected() {
        let root = root();
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, root.join(".rve")).unwrap();
        assert!(SceneWriterLease::try_acquire(&root).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(root.join(".rve")).unwrap();
        fs::create_dir(root.join(".rve")).unwrap();
        fs::write(outside.join("target"), b"unchanged").unwrap();
        symlink(outside.join("target"), root.join(".rve/.scene-write.lock")).unwrap();
        assert!(SceneWriterLease::try_acquire(&root).is_err());
        assert_eq!(fs::read(outside.join("target")).unwrap(), b"unchanged");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "helper subprocess invoked by cross-process crash test"]
    fn lease_child() {
        let root = PathBuf::from(std::env::var_os("RVE_SCENE_LEASE_ROOT").unwrap());
        let _lease = SceneWriterLease::try_acquire(&root).unwrap().unwrap();
        fs::write(root.join("ready"), b"ready").unwrap();
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn independent_process_reports_busy_and_crash_releases_lease() {
        let root = root();
        let mut child = ChildGuard(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "scene_writer::tests::lease_child", "--ignored"])
                .env("RVE_SCENE_LEASE_ROOT", &root)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !root.join("ready").exists() {
            assert!(Instant::now() < deadline, "child did not acquire the lease");
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "child exited prematurely"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(SceneWriterLease::try_acquire(&root).unwrap().is_none());
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        let lease = SceneWriterLease::try_acquire(&root).unwrap().unwrap();
        drop(lease);
        fs::remove_dir_all(root).unwrap();
    }
}
