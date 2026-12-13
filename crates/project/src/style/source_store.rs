//! Immutable, bounded source bytes. This does not create or manage scene ownership.
use crate::ProjectError;
use std::path::Path;

/// Total logical payload bytes, including crash-left temporary files, per store.
pub const RECIPE_STORE_MAX_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum number of payload and temporary files admitted by cooperative writers.
pub const RECIPE_STORE_MAX_ENTRIES: usize = 1024;

#[cfg(unix)]
mod unix {
    use super::*;
    use nix::{
        dir::Dir,
        errno::Errno,
        fcntl::{AtFlags, OFlag, open, openat},
        sys::stat::{Mode, SFlag, fstatat, mkdirat},
        unistd::{UnlinkatFlags, linkat, unlinkat},
    };
    use std::{
        fs::{self, File},
        io::{Read, Write},
        sync::{
            Mutex, TryLockError,
            atomic::{AtomicU64, Ordering},
        },
        thread,
        time::Duration,
    };

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    // Some OS advisory locks coordinate processes but not sibling threads.
    pub(super) static WRITER_MUTEX: Mutex<()> = Mutex::new(());
    const SCAN_LIMIT: usize = RECIPE_STORE_MAX_ENTRIES + 32;
    const LOCK: &str = ".write.lock";

    fn check_cancel(cancelled: &impl Fn() -> bool) -> Result<(), ProjectError> {
        if cancelled() {
            Err(ProjectError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn io(error: Errno) -> ProjectError {
        ProjectError::Io(error.into())
    }

    fn directory(parent: &File, name: &str) -> Result<File, ProjectError> {
        // Resolve every component relative to an already-open directory, never through a symlink.
        match mkdirat(parent, name, Mode::from_bits_truncate(0o700)) {
            Ok(()) | Err(Errno::EEXIST) => {}
            Err(error) => return Err(io(error)),
        }
        let fd = openat(
            parent,
            name,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(io)?;
        Ok(File::from(fd))
    }

    fn existing_directory(parent: &File, name: &str) -> Result<Option<File>, ProjectError> {
        // Read-only lookup never creates a missing namespace or follows a replacement link.
        match openat(
            parent,
            name,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => Ok(Some(File::from(fd))),
            Err(Errno::ENOENT) => Ok(None),
            Err(error) => Err(io(error)),
        }
    }

    fn source_name(hash: &str) -> Result<String, ProjectError> {
        if hash.len() != 64
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ProjectError::Invalid("invalid recipe source hash".into()));
        }
        Ok(format!("{hash}.json"))
    }

    fn source_json(bytes: &[u8]) -> Result<(), ProjectError> {
        if bytes.len() > super::super::MAX_SOURCE_BYTES {
            return Err(ProjectError::Invalid(
                "recipe source exceeds byte limit".into(),
            ));
        }
        // Validate JSON while retaining the exact caller-supplied UTF-8 and representation.
        let _: serde_json::Value = serde_json::from_slice(bytes)?;
        Ok(())
    }

    /// An fd-anchored source store. Scene files remain independently renderable without it.
    pub struct RecipeSourceStore {
        directory: File,
    }

    impl RecipeSourceStore {
        /// Open the project-owned namespace. The caller must supply a trusted project root.
        pub fn new(project_root: &Path) -> Result<Self, ProjectError> {
            let root = fs::canonicalize(project_root)?;
            let fd = open(
                &root,
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(io)?;
            let root = File::from(fd);
            let rve = directory(&root, ".rve")?;
            Ok(Self {
                directory: directory(&rve, "recipes")?,
            })
        }

        /// Open an existing namespace without changing the filesystem.
        pub fn open_existing(project_root: &Path) -> Result<Option<Self>, ProjectError> {
            let root = fs::canonicalize(project_root)?;
            let root = File::from(
                open(
                    &root,
                    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(io)?,
            );
            let Some(rve) = existing_directory(&root, ".rve")? else {
                return Ok(None);
            };
            Ok(existing_directory(&rve, "recipes")?.map(|directory| Self { directory }))
        }

        fn read_name(
            &self,
            name: &str,
            expected_hash: &str,
        ) -> Result<Option<Vec<u8>>, ProjectError> {
            self.read_name_cancellable(name, expected_hash, &|| false)
        }

        fn read_name_cancellable(
            &self,
            name: &str,
            expected_hash: &str,
            cancelled: &impl Fn() -> bool,
        ) -> Result<Option<Vec<u8>>, ProjectError> {
            self.read_name_cancellable_limit(
                name,
                expected_hash,
                super::super::MAX_SOURCE_BYTES as u64,
                cancelled,
            )
        }

        fn read_name_cancellable_limit(
            &self,
            name: &str,
            expected_hash: &str,
            budget: u64,
            cancelled: &impl Fn() -> bool,
        ) -> Result<Option<Vec<u8>>, ProjectError> {
            check_cancel(cancelled)?;
            let fd = match openat(
                &self.directory,
                name,
                OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => fd,
                Err(Errno::ENOENT) => return Ok(None),
                Err(error) => return Err(io(error)),
            };
            let mut file = File::from(fd);
            let limit = budget.min(super::super::MAX_SOURCE_BYTES as u64) as usize;
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Err(ProjectError::Invalid("invalid recipe source file".into()));
            }
            if metadata.len() > limit as u64 {
                return Err(ProjectError::Invalid(
                    "recipe source exceeds read budget".into(),
                ));
            }
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 16 * 1024];
            loop {
                check_cancel(cancelled)?;
                // Detect concurrent growth without retaining more than the declared source limit.
                let remaining = (limit + 1).saturating_sub(bytes.len());
                let take = remaining.min(chunk.len());
                if take == 0 {
                    break;
                }
                let read = file.read(&mut chunk[..take])?;
                if read == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..read]);
            }
            check_cancel(cancelled)?;
            if bytes.len() > limit {
                return Err(ProjectError::Invalid(
                    "recipe source exceeds read budget".into(),
                ));
            }
            source_json(&bytes)?;
            check_cancel(cancelled)?;
            if blake3::hash(&bytes).to_hex().as_str() != expected_hash {
                return Err(ProjectError::Invalid("recipe source hash mismatch".into()));
            }
            check_cancel(cancelled)?;
            Ok(Some(bytes))
        }

        /// Load exact bytes, verifying both the hash and bounded JSON structure.
        pub fn load(&self, hash: &str) -> Result<Option<Vec<u8>>, ProjectError> {
            self.read_name(&source_name(hash)?, hash)
        }

        /// Read bounded chunks and verify content while observing request cancellation.
        pub fn load_cancellable(
            &self,
            hash: &str,
            cancelled: impl Fn() -> bool,
        ) -> Result<Option<Vec<u8>>, ProjectError> {
            check_cancel(&cancelled)?;
            self.read_name_cancellable(&source_name(hash)?, hash, &cancelled)
        }

        /// Read at most the caller's source-byte budget while verifying its stored identity.
        pub fn load_bounded_cancellable(
            &self,
            hash: &str,
            budget: u64,
            cancelled: impl Fn() -> bool,
        ) -> Result<Option<Vec<u8>>, ProjectError> {
            check_cancel(&cancelled)?;
            self.read_name_cancellable_limit(&source_name(hash)?, hash, budget, &cancelled)
        }

        /// Publish exact JSON bytes once. Existing content is verified, never overwritten.
        pub fn store(&self, bytes: &[u8]) -> Result<String, ProjectError> {
            self.store_cancellable(bytes, || false)
        }

        /// Wait for cooperative writers cancellably and check again before source publication.
        pub fn store_cancellable(
            &self,
            bytes: &[u8],
            cancelled: impl Fn() -> bool,
        ) -> Result<String, ProjectError> {
            check_cancel(&cancelled)?;
            source_json(bytes)?;
            let hash = blake3::hash(bytes).to_hex().to_string();
            let name = source_name(&hash)?;
            let _thread_guard = loop {
                check_cancel(&cancelled)?;
                match WRITER_MUTEX.try_lock() {
                    Ok(guard) => break guard,
                    Err(TryLockError::Poisoned(_)) => {
                        return Err(ProjectError::Invalid(
                            "recipe store writer mutex poisoned".into(),
                        ));
                    }
                    Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(10)),
                }
            };
            let lock = File::from(
                openat(
                    &self.directory,
                    LOCK,
                    OFlag::O_CREAT | OFlag::O_RDWR | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::from_bits_truncate(0o600),
                )
                .map_err(io)?,
            );
            if !lock.metadata()?.is_file() {
                return Err(ProjectError::Invalid(
                    "recipe store lock is not a regular file".into(),
                ));
            }
            // The advisory lock coordinates engine writers; external mutation is not trusted.
            loop {
                check_cancel(&cancelled)?;
                match lock.try_lock() {
                    Ok(()) => break,
                    Err(fs::TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(10)),
                    Err(fs::TryLockError::Error(error)) => return Err(error.into()),
                }
            }
            check_cancel(&cancelled)?;
            if let Some(existing) = self.read_name(&name, &hash)? {
                if existing != bytes {
                    return Err(ProjectError::Invalid("recipe source collision".into()));
                }
                return Ok(hash);
            }
            self.check_quota(bytes.len() as u64, &cancelled)?;
            check_cancel(&cancelled)?;
            let temporary = format!(
                ".source-{}-{}.partial",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            );
            let fd = openat(
                &self.directory,
                temporary.as_str(),
                OFlag::O_CREAT
                    | OFlag::O_EXCL
                    | OFlag::O_WRONLY
                    | OFlag::O_NOFOLLOW
                    | OFlag::O_CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map_err(io)?;
            let mut file = File::from(fd);
            let result = (|| {
                file.write_all(bytes)?;
                file.sync_all()?;
                // Once the name is published a later cancellation must not turn success into failure.
                check_cancel(&cancelled)?;
                linkat(
                    &self.directory,
                    temporary.as_str(),
                    &self.directory,
                    name.as_str(),
                    AtFlags::empty(),
                )
                .map_err(io)?;
                // Reopen without following links and bind the visible name back to the content hash.
                if self.read_name(&name, &hash)?.as_deref() != Some(bytes) {
                    return Err(ProjectError::Invalid(
                        "published recipe source changed".into(),
                    ));
                }
                self.directory.sync_all()?;
                Ok(hash)
            })();
            // Only the private temporary name is removed; existing immutable sources survive errors.
            let _ = unlinkat(
                &self.directory,
                temporary.as_str(),
                UnlinkatFlags::NoRemoveDir,
            );
            result
        }

        fn check_quota(
            &self,
            reserved: u64,
            cancelled: &impl Fn() -> bool,
        ) -> Result<(), ProjectError> {
            let mut directory = Dir::openat(
                &self.directory,
                ".",
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(io)?;
            let mut scanned = 0usize;
            let mut count = 0usize;
            let mut total = 0u64;
            for entry in directory.iter() {
                check_cancel(cancelled)?;
                let entry = entry.map_err(io)?;
                let name = entry.file_name();
                if name.to_bytes() == b"." || name.to_bytes() == b".." {
                    continue;
                }
                scanned += 1;
                if scanned > SCAN_LIMIT {
                    return Err(ProjectError::Invalid(
                        "recipe store scan limit exceeded".into(),
                    ));
                }
                if name.to_bytes() == LOCK.as_bytes() {
                    continue;
                }
                let stat =
                    fstatat(&self.directory, name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(io)?;
                if SFlag::from_bits_truncate(stat.st_mode) != SFlag::S_IFREG {
                    return Err(ProjectError::Invalid(
                        "recipe store entry is not a regular file".into(),
                    ));
                }
                count += 1;
                total = total
                    .checked_add(
                        u64::try_from(stat.st_size)
                            .map_err(|_| ProjectError::Invalid("invalid source size".into()))?,
                    )
                    .ok_or_else(|| ProjectError::Invalid("recipe store size overflow".into()))?;
            }
            // A crash after linkat may leave both names; account both logical lengths.
            if count
                .checked_add(2)
                .is_none_or(|n| n > RECIPE_STORE_MAX_ENTRIES)
                || reserved
                    .checked_mul(2)
                    .and_then(|additional| total.checked_add(additional))
                    .is_none_or(|n| n > RECIPE_STORE_MAX_BYTES)
            {
                return Err(ProjectError::Invalid("recipe store quota exceeded".into()));
            }
            Ok(())
        }
    }
}

#[cfg(unix)]
pub use unix::RecipeSourceStore;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, sync::atomic::Ordering};

    fn root() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "rve-recipe-store-{}-{}",
            std::process::id(),
            crate::TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn readonly_open_preserves_missing_namespaces_and_rejects_links() {
        let root = root();
        assert!(RecipeSourceStore::open_existing(&root).unwrap().is_none());
        assert!(!root.join(".rve").exists());
        fs::create_dir(root.join(".rve")).unwrap();
        assert!(RecipeSourceStore::open_existing(&root).unwrap().is_none());
        assert!(!root.join(".rve/recipes").exists());
        let store = RecipeSourceStore::new(&root).unwrap();
        let hash = store.store(b"{\"retained\":true}").unwrap();
        let reopened = RecipeSourceStore::open_existing(&root).unwrap().unwrap();
        assert_eq!(
            reopened.load(&hash).unwrap().unwrap(),
            b"{\"retained\":true}"
        );
        let before = fs::read_dir(root.join(".rve/recipes")).unwrap().count();
        assert!(reopened.load(&"0".repeat(64)).unwrap().is_none());
        assert_eq!(
            fs::read_dir(root.join(".rve/recipes")).unwrap().count(),
            before
        );
        drop(reopened);
        fs::rename(root.join(".rve/recipes"), root.join("moved")).unwrap();
        symlink(root.join("moved"), root.join(".rve/recipes")).unwrap();
        assert!(RecipeSourceStore::open_existing(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancelled_reads_stop_between_chunks_without_changing_sources() {
        use std::cell::Cell;
        let root = root();
        let store = RecipeSourceStore::new(&root).unwrap();
        let bytes = format!("\"{}\"", "x".repeat(96 * 1024)).into_bytes();
        let hash = store.store(&bytes).unwrap();
        let checks = Cell::new(0);
        let result = store.load_cancellable(&hash, || {
            checks.set(checks.get() + 1);
            checks.get() >= 6
        });
        assert!(matches!(result, Err(ProjectError::Cancelled)));
        assert_eq!(checks.get(), 6);
        assert_eq!(store.load(&hash).unwrap().unwrap(), bytes);
        assert!(matches!(
            store.load_envelope_cancellable(&hash, || true),
            Err(ProjectError::Cancelled)
        ));
        // Valid JSON still must satisfy the strict typed envelope contract.
        assert!(store.load_envelope(&hash).is_err());
        assert_eq!(fs::read_dir(root.join(".rve/recipes")).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore]
    fn process_lock_wait_helper() {
        use std::{
            thread,
            time::{Duration, Instant},
        };
        let root = std::path::PathBuf::from(std::env::var_os("RVE_RECIPE_LOCK_TEST_ROOT").unwrap());
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".rve/recipes/.write.lock"))
            .unwrap();
        lock.lock().unwrap();
        fs::write(root.join("locked"), b"1").unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !root.join("release").exists() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn cancellation_interrupts_process_lock_wait_without_publication() {
        use std::{
            thread,
            time::{Duration, Instant},
        };
        let root = root();
        let store = RecipeSourceStore::new(&root).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "style::source_store::tests::process_lock_wait_helper",
                "--ignored",
            ])
            .env("RVE_RECIPE_LOCK_TEST_ROOT", &root)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !root.join("locked").exists() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let started = Instant::now();
        let result =
            store.store_cancellable(b"{}", || started.elapsed() >= Duration::from_millis(100));
        assert!(matches!(result, Err(ProjectError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(3));
        let entries: Vec<_> = fs::read_dir(root.join(".rve/recipes"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from(".write.lock")]);
        fs::write(root.join("release"), b"1").unwrap();
        assert!(child.wait().unwrap().success());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancellation_interrupts_thread_mutex_wait() {
        use std::time::{Duration, Instant};
        let root = root();
        let store = RecipeSourceStore::new(&root).unwrap();
        let guard = super::unix::WRITER_MUTEX.lock().unwrap();
        let started = Instant::now();
        let result =
            store.store_cancellable(b"{}", || started.elapsed() >= Duration::from_millis(100));
        drop(guard);
        assert!(matches!(result, Err(ProjectError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(fs::read_dir(root.join(".rve/recipes")).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exact_bytes_round_trip_deduplicate_and_detect_corruption() {
        let root = root();
        let store = RecipeSourceStore::new(&root).unwrap();
        // Preserve unusual whitespace, unknown future fields and Unicode exactly.
        let bytes = "{ \"definition\":{}, \"request\":{}, \"timing\":{\"type\":\"future\"}, \"boil\":null, \"label\":\"ışık\" }".as_bytes();
        let hash = store.store(bytes).unwrap();
        assert_eq!(store.store(bytes).unwrap(), hash);
        assert_eq!(store.load(&hash).unwrap().as_deref(), Some(bytes));
        assert!(store.store(b"not JSON").is_err());
        assert!(store.load("../bad").is_err());
        assert!(store.load(&"a".repeat(64)).unwrap().is_none());
        let path = root.join(".rve/recipes").join(format!("{hash}.json"));
        fs::write(&path, b"{\"changed\":true}").unwrap();
        assert!(store.load(&hash).is_err());
        assert!(store.store(bytes).is_err());
        assert_eq!(fs::read(path).unwrap(), b"{\"changed\":true}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn symlink_ancestors_and_entries_are_never_followed() {
        let root = root();
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, root.join(".rve")).unwrap();
        assert!(RecipeSourceStore::new(&root).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(root.join(".rve")).unwrap();
        let store = RecipeSourceStore::new(&root).unwrap();
        let payload = b"{\"x\":1}";
        let hash = blake3::hash(payload).to_hex().to_string();
        let target = outside.join("target");
        fs::write(&target, payload).unwrap();
        let entry = root.join(".rve/recipes").join(format!("{hash}.json"));
        symlink(&target, &entry).unwrap();
        assert!(store.load(&hash).is_err());
        assert!(store.store(payload).is_err());
        assert_eq!(fs::read(target).unwrap(), payload);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_writers_respect_lock_and_deduplicate() {
        let root = root();
        let mut workers = Vec::new();
        for _ in 0..8 {
            let root = root.clone();
            workers.push(std::thread::spawn(move || {
                let store = RecipeSourceStore::new(&root).unwrap();
                store.store(b"{\"concurrent\":true}").unwrap()
            }));
        }
        let hashes: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(hashes.iter().all(|hash| hash == &hashes[0]));
        let store = RecipeSourceStore::new(&root).unwrap();
        assert_eq!(
            store.load(&hashes[0]).unwrap().unwrap(),
            b"{\"concurrent\":true}"
        );
        assert_eq!(fs::read_dir(root.join(".rve/recipes")).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "invoked by process_writers_share_the_entry_quota"]
    fn process_writer_helper() {
        let root = std::env::var_os("RVE_SOURCE_STORE_TEST_ROOT").unwrap();
        let index = std::env::var("RVE_SOURCE_STORE_TEST_INDEX").unwrap();
        let store = RecipeSourceStore::new(Path::new(&root)).unwrap();
        store
            .store(format!("{{\"worker\":{index}}}").as_bytes())
            .unwrap();
    }

    #[test]
    fn process_writers_share_the_entry_quota() {
        let root = root();
        let _store = RecipeSourceStore::new(&root).unwrap();
        let directory = root.join(".rve/recipes");
        // Leave two names free: publication temporarily needs both final and staging names.
        for index in 0..RECIPE_STORE_MAX_ENTRIES - 2 {
            fs::write(directory.join(format!(".source-1-{index}.partial")), b"x").unwrap();
        }
        let mut workers = Vec::new();
        for index in 0..4 {
            workers.push(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "style::source_store::tests::process_writer_helper",
                        "--ignored",
                    ])
                    .env("RVE_SOURCE_STORE_TEST_ROOT", &root)
                    .env("RVE_SOURCE_STORE_TEST_INDEX", index.to_string())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap(),
            );
        }
        let successes = workers
            .iter_mut()
            .map(|worker| worker.wait().unwrap().success())
            .filter(|success| *success)
            .count();
        assert_eq!(successes, 1);
        assert_eq!(
            fs::read_dir(&directory).unwrap().count(),
            RECIPE_STORE_MAX_ENTRIES
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn quotas_include_crash_left_files_and_do_not_delete_them() {
        let root = root();
        let store = RecipeSourceStore::new(&root).unwrap();
        let dir = root.join(".rve/recipes");
        for index in 0..RECIPE_STORE_MAX_ENTRIES - 1 {
            fs::write(dir.join(format!(".source-1-{index}.partial")), b"x").unwrap();
        }
        // A single free entry is insufficient for the hard-link publication window.
        assert!(store.store(b"{}").is_err());
        fs::write(dir.join(".source-1-extra.partial"), b"x").unwrap();
        assert!(store.store(b"{}").is_err());
        assert_eq!(
            fs::read_dir(dir).unwrap().count(),
            RECIPE_STORE_MAX_ENTRIES + 1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn byte_quotas_reject_oversized_input_and_reserved_disk_capacity() {
        let root = root();
        let store = RecipeSourceStore::new(&root).unwrap();
        let too_large = vec![b' '; super::super::MAX_SOURCE_BYTES + 1];
        assert!(store.store(&too_large).is_err());
        // A sparse file exercises byte admission without writing 128 MiB to the SSD.
        let path = root.join(".rve/recipes/.source-1-0.partial");
        let file = fs::File::create(&path).unwrap();
        // Two logical copies of the two-byte source must fit before linking.
        file.set_len(RECIPE_STORE_MAX_BYTES - 3).unwrap();
        assert!(store.store(b"{}").is_err());
        file.set_len(RECIPE_STORE_MAX_BYTES - 4).unwrap();
        assert!(store.store(b"{}").is_ok());
        assert_eq!(file.metadata().unwrap().len(), RECIPE_STORE_MAX_BYTES - 4);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn open_descriptor_does_not_follow_a_replaced_directory_symlink() {
        let root = root();
        let store = RecipeSourceStore::new(&root).unwrap();
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::rename(root.join(".rve/recipes"), root.join("detached")).unwrap();
        symlink(&outside, root.join(".rve/recipes")).unwrap();
        let hash = store.store(b"{} ").unwrap();
        assert_eq!(store.load(&hash).unwrap().unwrap(), b"{} ");
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
        assert!(RecipeSourceStore::new(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(not(unix))]
pub struct RecipeSourceStore;

#[cfg(not(unix))]
impl RecipeSourceStore {
    /// Descriptor-relative storage is required; unsupported systems fail closed.
    pub fn new(_project_root: &Path) -> Result<Self, ProjectError> {
        Err(ProjectError::Invalid(
            "secure recipe source storage is unavailable on this platform".into(),
        ))
    }
    pub fn open_existing(_project_root: &Path) -> Result<Option<Self>, ProjectError> {
        Err(ProjectError::Invalid(
            "secure recipe source storage is unavailable on this platform".into(),
        ))
    }
    pub fn load(&self, _hash: &str) -> Result<Option<Vec<u8>>, ProjectError> {
        Err(ProjectError::Invalid(
            "secure recipe source storage is unavailable on this platform".into(),
        ))
    }
    pub fn load_cancellable(
        &self,
        _hash: &str,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Vec<u8>>, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        Err(ProjectError::Invalid(
            "secure recipe source storage is unavailable on this platform".into(),
        ))
    }
    /// Unsupported targets reject bounded access as well.
    pub fn load_bounded_cancellable(
        &self,
        _hash: &str,
        _budget: u64,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Vec<u8>>, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        Err(ProjectError::Invalid(
            "secure recipe source storage is unavailable on this platform".into(),
        ))
    }
    pub fn store(&self, _bytes: &[u8]) -> Result<String, ProjectError> {
        Err(ProjectError::Invalid(
            "secure recipe source storage is unavailable on this platform".into(),
        ))
    }
    pub fn store_cancellable(
        &self,
        _bytes: &[u8],
        cancelled: impl Fn() -> bool,
    ) -> Result<String, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        Err(ProjectError::Invalid(
            "secure recipe source storage is unavailable on this platform".into(),
        ))
    }
}
