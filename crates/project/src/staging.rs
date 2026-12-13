//! Bounded recovery of marked private stages; published output paths are never accepted here.

use std::{
    fmt,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const PARENT_LOCK: &str = ".rve-staging.lock";
const OWNER: &str = "owner.lock";
const MARKER_LIMIT: u64 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageKind {
    Bundle,
    AudioInput,
    Envelope,
    CacheFrame,
    MediaImport,
    CapturedArchive,
    CapturedRestore,
}

impl StageKind {
    fn prefix(self) -> &'static str {
        match self {
            Self::Bundle => ".rve-bundle-",
            Self::AudioInput => ".rve-audio-",
            Self::Envelope => ".rve-envelope-",
            Self::CacheFrame => ".rve-cache-frame-",
            Self::MediaImport => ".rve-media-import-",
            Self::CapturedArchive => ".rve-captured-archive-",
            Self::CapturedRestore => ".rve-captured-restore-",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Bundle => "bundle",
            Self::AudioInput => "audio_input",
            Self::Envelope => "envelope",
            Self::CacheFrame => "cache_frame",
            Self::MediaImport => "media_import",
            Self::CapturedArchive => "captured_archive",
            Self::CapturedRestore => "captured_restore",
        }
    }

    fn payload(self) -> &'static str {
        match self {
            Self::Bundle => "payload",
            Self::AudioInput => "payload.wav",
            Self::Envelope => "payload.env",
            Self::CacheFrame => "payload.rgba",
            Self::MediaImport => "payload",
            Self::CapturedArchive => "payload",
            Self::CapturedRestore => "payload",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SweepLimits {
    pub max_entries: usize,
    pub max_candidates: usize,
    pub max_children: usize,
}

impl Default for SweepLimits {
    fn default() -> Self {
        Self {
            max_entries: 4096,
            max_candidates: 128,
            max_children: 8,
        }
    }
}

impl SweepLimits {
    fn validate(&self) -> Result<(), StagingError> {
        if self.max_entries == 0
            || self.max_entries > 65_536
            || self.max_candidates == 0
            || self.max_candidates > 1024
            || self.max_children == 0
            || self.max_children > 16
        {
            return Err(StagingError::InvalidLimits);
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SweepReport {
    pub entries: usize,
    pub candidates: usize,
    pub removed: usize,
    pub active: usize,
    pub preserved: usize,
    pub reclaimed_bytes: u64,
}

#[derive(Debug)]
pub enum StagingError {
    Io(io::Error),
    Busy,
    Budget(&'static str),
    InvalidLimits,
}

impl fmt::Display for StagingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "staging I/O: {error}"),
            Self::Busy => f.write_str("staging namespace is busy"),
            Self::Budget(name) => write!(f, "staging {name} budget exhausted"),
            Self::InvalidLimits => f.write_str("invalid bounded staging sweep limits"),
        }
    }
}

impl std::error::Error for StagingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for StagingError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn try_lock(file: &File) -> Result<(), StagingError> {
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => StagingError::Busy,
        TryLockError::Error(error) => StagingError::Io(error),
    })
}

fn options(create_new: bool) -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(create_new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn regular(path: &Path) -> io::Result<bool> {
    Ok(fs::symlink_metadata(path)?.file_type().is_file())
}

fn parent_lock(parent: &Path) -> Result<File, StagingError> {
    let path = parent.join(PARENT_LOCK);
    let file = match options(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if !regular(&path)? {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "staging namespace lock must be a regular file",
                )
                .into());
            }
            // This reserved coordination file is never truncated, interpreted as payload, or unlinked.
            options(false).open(path)?
        }
        Err(error) => return Err(error.into()),
    };
    if !file.metadata()?.is_file() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "invalid staging namespace lock").into(),
        );
    }
    try_lock(&file)?;
    Ok(file)
}

fn pair(value: &str) -> bool {
    let Some((left, right)) = value.split_once('-') else {
        return false;
    };
    !left.is_empty()
        && !right.is_empty()
        && left.len() <= 20
        && right.len() <= 20
        && left.bytes().all(|x| x.is_ascii_digit())
        && right.bytes().all(|x| x.is_ascii_digit())
}

fn stage_name(name: &str, kind: StageKind) -> bool {
    name.strip_prefix(kind.prefix())
        .and_then(|x| x.strip_suffix(".partial"))
        .is_some_and(pair)
}

fn marker(kind: StageKind, name: &str) -> Vec<u8> {
    format!("RVE_PRIVATE_STAGE_V1\n{}\n{name}\n", kind.label()).into_bytes()
}

fn child_name(name: &str, kind: StageKind) -> bool {
    if name == OWNER || name == kind.payload() {
        return true;
    }
    if kind != StageKind::Bundle {
        return false;
    }
    if let Some(value) = name
        .strip_prefix(".payload.rve-")
        .or_else(|| name.strip_prefix(".payload.audio-"))
    {
        return value.strip_suffix(".partial").is_some_and(pair);
    }
    name.strip_prefix(".payload.")
        .and_then(|x| {
            x.strip_suffix(".new.partial")
                .or_else(|| x.strip_suffix(".write.partial"))
        })
        .is_some_and(pair)
}

fn private_directory(path: &Path) -> io::Result<bool> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_dir() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

// Validate every child before deleting any child, with a fixed allocation/work ceiling.
fn children(
    directory: &Path,
    kind: StageKind,
    limits: &SweepLimits,
) -> Result<Option<Vec<PathBuf>>, StagingError> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        if paths.len() >= limits.max_children {
            return Err(StagingError::Budget("child entries"));
        }
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Ok(None);
        };
        if !child_name(name, kind) || !entry.file_type()?.is_file() {
            return Ok(None);
        }
        paths.push(entry.path());
    }
    Ok(Some(paths))
}

fn remove_owned(directory: &Path, paths: Vec<PathBuf>, owner: File) -> Result<u64, StagingError> {
    let mut bytes = 0u64;
    for path in paths
        .iter()
        .filter(|path| path.file_name().is_some_and(|name| name != OWNER))
    {
        bytes = bytes.saturating_add(fs::symlink_metadata(path)?.len());
        fs::remove_file(path)?;
    }
    // Close before unlinking the marker for platforms that prohibit deleting an open locked file.
    // The short parent lock remains held, so another cooperating creator/sweeper cannot reuse it.
    drop(owner);
    fs::remove_file(directory.join(OWNER))?;
    fs::remove_dir(directory)?;
    Ok(bytes)
}

fn sweep_locked(
    parent: &Path,
    kind: StageKind,
    limits: &SweepLimits,
) -> Result<SweepReport, StagingError> {
    let mut report = SweepReport::default();
    for entry in fs::read_dir(parent)? {
        if report.entries >= limits.max_entries {
            return Err(StagingError::Budget("parent entries"));
        }
        report.entries += 1;
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !stage_name(name, kind) {
            continue;
        }
        if report.candidates >= limits.max_candidates {
            return Err(StagingError::Budget("candidate stages"));
        }
        report.candidates += 1;
        let directory = entry.path();
        let owner_path = directory.join(OWNER);
        if !private_directory(&directory)? || !regular(&owner_path).unwrap_or(false) {
            report.preserved += 1;
            continue;
        }
        let mut owner = options(false).open(&owner_path)?;
        match try_lock(&owner) {
            Err(StagingError::Busy) => {
                report.active += 1;
                continue;
            }
            Err(error) => return Err(error),
            Ok(()) => {}
        }
        let mut contents = Vec::new();
        (&mut owner)
            .take(MARKER_LIMIT + 1)
            .read_to_end(&mut contents)?;
        if contents != marker(kind, name) {
            report.preserved += 1;
            continue;
        }
        let Some(paths) = children(&directory, kind, limits)? else {
            report.preserved += 1;
            continue;
        };
        report.reclaimed_bytes = report
            .reclaimed_bytes
            .saturating_add(remove_owned(&directory, paths, owner)?);
        report.removed += 1;
    }
    Ok(report)
}

pub fn sweep(
    parent: &Path,
    kind: StageKind,
    limits: &SweepLimits,
) -> Result<SweepReport, StagingError> {
    limits.validate()?;
    let parent = parent.canonicalize()?;
    let _namespace = parent_lock(&parent)?;
    sweep_locked(&parent, kind, limits)
}

#[derive(Debug)]
pub struct OwnedStage {
    parent: PathBuf,
    directory: PathBuf,
    payload: PathBuf,
    owner: Option<File>,
    kind: StageKind,
    limits: SweepLimits,
    media_identity: Option<MediaStageIdentity>,
}

#[derive(Debug)]
struct MediaStageIdentity {
    parent: crate::captured_io::FileIdentity,
    directory: crate::captured_io::FileIdentity,
    owner: crate::captured_io::FileIdentity,
}

impl MediaStageIdentity {
    fn still_owned(&self, parent: &Path, directory: &Path) -> bool {
        self.parent.matches_path(parent).unwrap_or(false)
            && self.directory.matches_path(directory).unwrap_or(false)
            && self
                .owner
                .matches_path(&directory.join(OWNER))
                .unwrap_or(false)
    }
}

impl OwnedStage {
    pub fn new(parent: &Path, kind: StageKind, limits: &SweepLimits) -> Result<Self, StagingError> {
        // Media import never sweeps another operation's abandoned private stage.
        let owned_only = matches!(
            kind,
            StageKind::MediaImport | StageKind::CapturedArchive | StageKind::CapturedRestore
        );
        Self::create(parent, kind, limits, !owned_only, None)
    }

    /// Import staging never sweeps work that may belong to another operation.
    pub(crate) fn new_media_import(
        parent: &Path,
        expected_parent: &crate::captured_io::FileIdentity,
        limits: &SweepLimits,
    ) -> Result<Self, StagingError> {
        Self::create(
            parent,
            StageKind::MediaImport,
            limits,
            false,
            Some(expected_parent),
        )
    }

    /// Archive staging uses the same owned-only cleanup contract as media.
    pub(crate) fn new_captured_archive(
        parent: &Path,
        expected_parent: &crate::captured_io::FileIdentity,
        limits: &SweepLimits,
    ) -> Result<Self, StagingError> {
        Self::create(
            parent,
            StageKind::CapturedArchive,
            limits,
            false,
            Some(expected_parent),
        )
    }

    /// Restore owns its staging directory and never sweeps another job.
    pub(crate) fn new_captured_restore(
        parent: &Path,
        expected_parent: &crate::captured_io::FileIdentity,
        limits: &SweepLimits,
    ) -> Result<Self, StagingError> {
        Self::create(
            parent,
            StageKind::CapturedRestore,
            limits,
            false,
            Some(expected_parent),
        )
    }

    fn create(
        parent: &Path,
        kind: StageKind,
        limits: &SweepLimits,
        sweep: bool,
        expected_parent: Option<&crate::captured_io::FileIdentity>,
    ) -> Result<Self, StagingError> {
        limits.validate()?;
        if let Some(expected) = expected_parent
            && (!expected.matches_path(parent)? || parent.canonicalize()? != parent)
        {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "media staging parent changed").into(),
            );
        }
        let parent = parent.canonicalize()?;
        let _namespace = parent_lock(&parent)?;
        if let Some(expected) = expected_parent
            && !expected.matches_path(&parent)?
        {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "media staging parent changed").into(),
            );
        }
        let media_parent = if matches!(
            kind,
            StageKind::MediaImport | StageKind::CapturedArchive | StageKind::CapturedRestore
        ) {
            Some(crate::captured_io::FileIdentity::from_path(&parent)?)
        } else {
            None
        };
        if sweep {
            sweep_locked(&parent, kind, limits)?;
        } else {
            // Count this separate namespace without deleting abandoned or live stages.
            let mut candidates = 0usize;
            for (entries, entry) in fs::read_dir(&parent)?.enumerate() {
                if entries >= limits.max_entries {
                    return Err(StagingError::Budget("parent entries"));
                }
                let entry = entry?;
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| stage_name(name, kind))
                {
                    candidates += 1;
                    if candidates >= limits.max_candidates {
                        return Err(StagingError::Budget("candidate stages"));
                    }
                }
            }
        }
        for _ in 0..32 {
            let name = format!(
                "{}{}-{}.partial",
                kind.prefix(),
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let directory = parent.join(&name);
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&directory) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
                Ok(()) => {}
            }
            let path = directory.join(OWNER);
            let created = (|| -> Result<(File, Option<MediaStageIdentity>), StagingError> {
                let mut owner = options(true).open(&path)?;
                try_lock(&owner)?;
                owner.write_all(&marker(kind, &name))?;
                owner.sync_all()?;
                if !private_directory(&directory)? {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "filesystem cannot enforce private staging permissions",
                    )
                    .into());
                }
                let media_identity = if let Some(parent_identity) = media_parent {
                    let identity = MediaStageIdentity {
                        parent: parent_identity,
                        directory: crate::captured_io::FileIdentity::from_path(&directory)?,
                        owner: crate::captured_io::FileIdentity::from_file(&owner)?,
                    };
                    if expected_parent.is_some_and(|expected| !expected.matches(&identity.parent))
                        || !identity.still_owned(&parent, &directory)
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "media staging identity changed",
                        )
                        .into());
                    }
                    Some(identity)
                } else {
                    None
                };
                Ok((owner, media_identity))
            })();
            match created {
                Ok((owner, media_identity)) => {
                    return Ok(Self {
                        payload: directory.join(kind.payload()),
                        directory,
                        parent,
                        owner: Some(owner),
                        kind,
                        limits: limits.clone(),
                        media_identity,
                    });
                }
                Err(error) => {
                    if !matches!(
                        kind,
                        StageKind::MediaImport
                            | StageKind::CapturedArchive
                            | StageKind::CapturedRestore
                    ) {
                        let _ = fs::remove_file(&path);
                        let _ = fs::remove_dir(&directory);
                    }
                    return Err(error);
                }
            }
        }
        Err(StagingError::Budget("unique stage names"))
    }

    pub fn payload(&self) -> &Path {
        &self.payload
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Confirm that a private media/archive stage still names its captured owner and directories.
    pub(crate) fn is_still_owned(&self) -> bool {
        self.media_identity
            .as_ref()
            .is_some_and(|identity| identity.still_owned(&self.parent, &self.directory))
    }
}

impl Drop for OwnedStage {
    fn drop(&mut self) {
        let media_identity = self.media_identity.take();
        // A moved/replaced namespace must not redirect cleanup to another directory.
        if media_identity
            .as_ref()
            .is_some_and(|identity| !identity.still_owned(&self.parent, &self.directory))
        {
            return;
        }
        // Busy cleanup defers safely: closing our marker lock makes this stage recoverable later.
        let Ok(_namespace) = parent_lock(&self.parent) else {
            return;
        };
        if media_identity
            .as_ref()
            .is_some_and(|identity| !identity.still_owned(&self.parent, &self.directory))
        {
            return;
        }
        // Windows file identities hold handles; close them before unlinking the owned files.
        drop(media_identity);
        let Ok(Some(paths)) = children(&self.directory, self.kind, &self.limits) else {
            return;
        };
        if let Some(owner) = self.owner.take() {
            let _ = remove_owned(&self.directory, paths, owner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    struct Root(PathBuf);

    impl Root {
        fn new() -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../.tmp/staging-tests")
                .join(format!(
                    "{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
            fs::create_dir_all(&root).unwrap();
            Self(root.canonicalize().unwrap())
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn stale(root: &Path, kind: StageKind) -> PathBuf {
        let name = format!(
            "{}999-{}.partial",
            kind.prefix(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = root.join(&name);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).unwrap();
        fs::write(path.join(OWNER), marker(kind, &name)).unwrap();
        fs::write(path.join(kind.payload()), b"stale private payload").unwrap();
        path
    }

    #[test]
    fn child_process_holds_owned_stage() {
        let Some(root) = std::env::var_os("RVE_STAGE_CHILD_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let kind = if std::env::var_os("RVE_STAGE_CHILD_CACHE").is_some() {
            StageKind::CacheFrame
        } else if std::env::var_os("RVE_STAGE_CHILD_ENVELOPE").is_some() {
            StageKind::Envelope
        } else if std::env::var_os("RVE_STAGE_CHILD_AUDIO").is_some() {
            StageKind::AudioInput
        } else {
            StageKind::Bundle
        };
        let stage = OwnedStage::new(&root, kind, &SweepLimits::default()).unwrap();
        fs::write(stage.payload(), b"child private payload").unwrap();
        if kind == StageKind::Bundle {
            fs::write(
                stage.directory().join(".payload.rve-123-4.partial"),
                b"incomplete encoder",
            )
            .unwrap();
        }
        fs::write(root.join("ready"), stage.directory().to_str().unwrap()).unwrap();
        // Parent kills this real Rust process while this guard and OS lock remain alive.
        let _ = std::io::stdin().read(&mut [0u8; 1]);
        drop(stage);
    }

    #[test]
    fn cache_stage_unknown_children_are_preserved_before_any_cleanup() {
        let root = Root::new();
        let directory = stale(&root.0, StageKind::CacheFrame);
        fs::write(directory.join("user-data"), b"preserve").unwrap();
        let report = sweep(&root.0, StageKind::CacheFrame, &SweepLimits::default()).unwrap();
        assert_eq!(report.removed, 0);
        assert_eq!(report.preserved, 1);
        assert_eq!(fs::read(directory.join("user-data")).unwrap(), b"preserve");
        assert!(directory.join(StageKind::CacheFrame.payload()).exists());
    }

    #[test]
    fn killed_rust_process_is_recovered_and_live_process_is_preserved() {
        for kind in [
            StageKind::Bundle,
            StageKind::AudioInput,
            StageKind::Envelope,
            StageKind::CacheFrame,
        ] {
            let root = Root::new();
            fs::write(root.0.join("published.mp4"), b"published public data").unwrap();
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .arg("child_process_holds_owned_stage")
                .arg("--nocapture")
                .env("RVE_STAGE_CHILD_ROOT", &root.0)
                .env_remove("RVE_STAGE_CHILD_AUDIO")
                .env_remove("RVE_STAGE_CHILD_ENVELOPE")
                .env_remove("RVE_STAGE_CHILD_CACHE")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if kind == StageKind::AudioInput {
                command.env("RVE_STAGE_CHILD_AUDIO", "1");
            }
            if kind == StageKind::Envelope {
                command.env("RVE_STAGE_CHILD_ENVELOPE", "1");
            }
            if kind == StageKind::CacheFrame {
                command.env("RVE_STAGE_CHILD_CACHE", "1");
            }
            let mut child = command.spawn().unwrap();
            let start = Instant::now();
            let directory = loop {
                if let Ok(path) = fs::read_to_string(root.0.join("ready")) {
                    let path = PathBuf::from(path);
                    if path.is_dir() && path.join(OWNER).is_file() {
                        break path;
                    }
                }
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "child must stay alive with its lock"
                );
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "child stage startup timeout"
                );
                std::thread::sleep(Duration::from_millis(10));
            };
            let live = sweep(&root.0, kind, &SweepLimits::default()).unwrap();
            assert_eq!(live.active, 1);
            assert_eq!(live.removed, 0);
            assert!(directory.join(kind.payload()).is_file());
            child.kill().unwrap();
            assert!(!child.wait().unwrap().success());
            let recovered = sweep(&root.0, kind, &SweepLimits::default()).unwrap();
            assert_eq!(recovered.removed, 1);
            assert!(recovered.reclaimed_bytes > 0);
            assert!(!directory.exists());
            assert_eq!(
                fs::read(root.0.join("published.mp4")).unwrap(),
                b"published public data"
            );
        }
    }

    #[test]
    fn valid_drop_and_sweep_never_remove_public_hardlinks() {
        let root = Root::new();
        let stage = OwnedStage::new(&root.0, StageKind::Bundle, &SweepLimits::default()).unwrap();
        let directory = stage.directory().to_path_buf();
        fs::write(stage.payload(), b"committed data").unwrap();
        fs::hard_link(stage.payload(), root.0.join("final.mp4")).unwrap();
        drop(stage);
        assert!(!directory.exists());
        assert_eq!(
            fs::read(root.0.join("final.mp4")).unwrap(),
            b"committed data"
        );
        assert_eq!(
            sweep(&root.0, StageKind::Bundle, &SweepLimits::default())
                .unwrap()
                .removed,
            0
        );
    }

    #[test]
    fn malformed_unknown_legacy_and_symlink_children_are_preserved() {
        let root = Root::new();
        let malformed = stale(&root.0, StageKind::Bundle);
        fs::write(malformed.join(OWNER), b"RVE_PRIVATE_STAGE_V999\n").unwrap();
        let unknown = stale(&root.0, StageKind::Bundle);
        fs::write(unknown.join("user-notes.txt"), b"do not remove").unwrap();
        let unmarked = stale(&root.0, StageKind::Bundle);
        fs::remove_file(unmarked.join(OWNER)).unwrap();
        let oversized = stale(&root.0, StageKind::Bundle);
        fs::write(oversized.join(OWNER), vec![b'x'; 4096]).unwrap();
        fs::write(
            root.0.join(".audio-111-2.wav.partial"),
            b"legacy unmarked WAV",
        )
        .unwrap();
        #[cfg(unix)]
        let symlinked = {
            let directory = stale(&root.0, StageKind::Bundle);
            fs::remove_file(directory.join("payload")).unwrap();
            std::os::unix::fs::symlink(
                root.0.join(".audio-111-2.wav.partial"),
                directory.join("payload"),
            )
            .unwrap();
            directory
        };
        let report = sweep(&root.0, StageKind::Bundle, &SweepLimits::default()).unwrap();
        assert_eq!(report.removed, 0);
        assert!(report.preserved >= 3);
        for path in [&malformed, &unknown, &unmarked, &oversized] {
            assert!(path.exists());
        }
        #[cfg(unix)]
        assert!(symlinked.exists());
        assert_eq!(
            fs::read(root.0.join(".audio-111-2.wav.partial")).unwrap(),
            b"legacy unmarked WAV"
        );
    }

    #[test]
    fn budgets_are_explicit_and_unknown_children_are_not_partially_deleted() {
        let root = Root::new();
        let directory = stale(&root.0, StageKind::Bundle);
        for id in 0..8 {
            fs::write(
                directory.join(format!(".payload.rve-123-{id}.partial")),
                b"x",
            )
            .unwrap();
        }
        assert!(matches!(
            sweep(&root.0, StageKind::Bundle, &SweepLimits::default()),
            Err(StagingError::Budget("child entries"))
        ));
        assert!(directory.join("payload").exists());
        let limits = SweepLimits {
            max_entries: 1,
            ..SweepLimits::default()
        };
        assert!(matches!(
            sweep(&root.0, StageKind::AudioInput, &limits),
            Err(StagingError::Budget("parent entries"))
        ));
        let invalid = SweepLimits {
            max_entries: usize::MAX,
            ..SweepLimits::default()
        };
        assert!(matches!(
            sweep(&root.0, StageKind::Bundle, &invalid),
            Err(StagingError::InvalidLimits)
        ));
        let first = stale(&root.0, StageKind::AudioInput);
        let second = stale(&root.0, StageKind::AudioInput);
        let limited = SweepLimits {
            max_candidates: 1,
            ..SweepLimits::default()
        };
        assert!(matches!(
            sweep(&root.0, StageKind::AudioInput, &limited),
            Err(StagingError::Budget("candidate stages"))
        ));
        // Earlier fully validated stale candidates may be reclaimed before a later budget error.
        assert_ne!(first.exists(), second.exists());
    }

    #[test]
    fn busy_namespace_defers_drop_for_later_safe_recovery() {
        let root = Root::new();
        let stage =
            OwnedStage::new(&root.0, StageKind::AudioInput, &SweepLimits::default()).unwrap();
        fs::write(stage.payload(), b"snapshot").unwrap();
        let directory = stage.directory().to_path_buf();
        let namespace = parent_lock(&root.0).unwrap();
        assert!(matches!(
            sweep(&root.0, StageKind::AudioInput, &SweepLimits::default()),
            Err(StagingError::Busy)
        ));
        drop(stage);
        assert!(directory.exists());
        drop(namespace);
        assert_eq!(
            sweep(&root.0, StageKind::AudioInput, &SweepLimits::default())
                .unwrap()
                .removed,
            1
        );
    }

    #[test]
    fn reserved_coordination_file_is_never_truncated_or_removed() {
        let root = Root::new();
        let path = root.0.join(PARENT_LOCK);
        fs::write(&path, b"existing regular-file contents").unwrap();
        let stage = OwnedStage::new(&root.0, StageKind::Bundle, &SweepLimits::default()).unwrap();
        drop(stage);
        assert_eq!(fs::read(path).unwrap(), b"existing regular-file contents");
    }
}
