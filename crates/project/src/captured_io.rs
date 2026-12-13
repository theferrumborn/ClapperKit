//! Bounded serialization and descriptor-based admission for captured inputs.

use crate::ProjectError;
use rve_scene::Scene;
use std::{
    fs::{File, Metadata},
    io::{self, Read, Write},
    path::Path,
};

/// An opened filesystem identity, retained through a staged publication.
#[derive(Debug)]
pub(crate) struct FileIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    _handle: File,
    #[cfg(windows)]
    handle: same_file::Handle,
}

impl FileIdentity {
    pub(crate) fn from_file(file: &File) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = file.metadata()?;
            Ok(Self {
                dev: metadata.dev(),
                ino: metadata.ino(),
                // Keep the inode alive while its identity authorizes publication or cleanup.
                _handle: file.try_clone()?,
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                handle: same_file::Handle::from_file(file.try_clone()?)?,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = file;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "filesystem identity is unavailable",
            ))
        }
    }

    pub(crate) fn from_path(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let mut options = std::fs::OpenOptions::new();
            options.read(true);
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let access = nix::libc::O_PATH;
            #[cfg(target_vendor = "apple")]
            let access = nix::libc::O_EVTONLY;
            #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
            let access = 0;
            // Identity checks do not read media; nonblocking flags also avoid FIFO stalls.
            options.custom_flags(access | nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY);
            let file = options.open(path)?;
            Self::from_file(&file)
        }
        #[cfg(windows)]
        {
            Ok(Self {
                handle: same_file::Handle::from_path(path)?,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "filesystem identity is unavailable",
            ))
        }
    }

    pub(crate) fn matches(&self, other: &Self) -> bool {
        #[cfg(unix)]
        {
            self.dev == other.dev && self.ino == other.ino
        }
        #[cfg(windows)]
        {
            self.handle == other.handle
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = other;
            false
        }
    }

    pub(crate) fn matches_path(&self, path: &Path) -> io::Result<bool> {
        match Self::from_path(path) {
            Ok(other) => Ok(self.matches(&other)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Serialize the same compact scene representation used for content identity.
///
/// The limit is enforced while serde writes, before a scene-sized buffer can be
/// allocated. A sink can be used for admission, or a BLAKE3 hasher for identity.
pub(crate) fn write_bounded_scene(
    scene: &Scene,
    limit: u64,
    sink: impl Write,
) -> Result<u64, ProjectError> {
    encode_bounded_scene(scene, limit, sink, false)
}

/// Serialize an editable scene with the GUI's pretty JSON format and a hard byte limit.
pub fn write_bounded_pretty_scene(
    scene: &Scene,
    limit: u64,
    sink: impl Write,
) -> Result<u64, ProjectError> {
    encode_bounded_scene(scene, limit, sink, true)
}

fn encode_bounded_scene(
    scene: &Scene,
    limit: u64,
    sink: impl Write,
    pretty: bool,
) -> Result<u64, ProjectError> {
    struct Bounded<W> {
        sink: W,
        remaining: u64,
        exceeded: bool,
    }
    impl<W: Write> Write for Bounded<W> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let length = match u64::try_from(bytes.len()) {
                Ok(length) => length,
                Err(_) => {
                    self.exceeded = true;
                    return Err(io::Error::other("serialized scene byte limit exceeded"));
                }
            };
            if length > self.remaining {
                self.exceeded = true;
                return Err(io::Error::other("serialized scene byte limit exceeded"));
            }
            let written = self.sink.write(bytes)?;
            self.remaining -= written as u64;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.sink.flush()
        }
    }
    let mut writer = Bounded {
        sink,
        remaining: limit,
        exceeded: false,
    };
    // Both encodings enforce the limit on emitted bytes, including indentation.
    let result = if pretty {
        serde_json::to_writer_pretty(&mut writer, scene)
    } else {
        serde_json::to_writer(&mut writer, scene)
    };
    if writer.exceeded {
        return Err(ProjectError::Invalid(
            "serialized scene exceeds the captured scene byte limit".into(),
        ));
    }
    result.map_err(ProjectError::Json)?;
    Ok(limit - writer.remaining)
}

/// A path comparison alone is insufficient if the selected file changed after resolution.
pub(crate) fn aliases_opened_file(
    existing: &Path,
    selected: &Path,
    opened: &Metadata,
) -> Result<bool, ProjectError> {
    if existing == selected
        || existing.canonicalize().is_ok_and(|path| path == selected)
        || crate::same_file(existing, selected)?
    {
        return Ok(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let existing = match std::fs::metadata(existing) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        Ok(existing.dev() == opened.dev() && existing.ino() == opened.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = opened;
        Ok(false)
    }
}

/// Read from the already admitted regular-file descriptor with bounded growth.
pub(crate) fn read_captured_asset(
    file: File,
    metadata: &Metadata,
    limit: u64,
    cancelled: &mut impl FnMut() -> bool,
    kind: &str,
) -> Result<Vec<u8>, ProjectError> {
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    if metadata.len() > limit {
        return Err(ProjectError::Invalid(format!(
            "{kind} asset byte budget exceeded"
        )));
    }
    let read_limit = limit
        .checked_add(1)
        .ok_or_else(|| ProjectError::Invalid(format!("{kind} asset read limit overflows")))?;
    let mut reader = file.take(read_limit);
    let mut bytes = Vec::new();
    let initial = usize::try_from(metadata.len())
        .map_err(|_| ProjectError::Invalid(format!("{kind} asset allocation is too large")))?;
    bytes
        .try_reserve_exact(initial)
        .map_err(|_| ProjectError::Invalid(format!("{kind} asset allocation failed")))?;
    let mut buffer = [0_u8; 8192];
    loop {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let length = bytes
            .len()
            .checked_add(count)
            .ok_or_else(|| ProjectError::Invalid(format!("{kind} asset byte count overflows")))?;
        if u64::try_from(length).map_or(true, |length| length > limit) {
            return Err(ProjectError::Invalid(format!(
                "{kind} asset grew beyond its byte budget"
            )));
        }
        bytes
            .try_reserve(count)
            .map_err(|_| ProjectError::Invalid(format!("{kind} asset allocation failed")))?;
        bytes.extend_from_slice(&buffer[..count]);
    }
    if bytes.is_empty() {
        return Err(ProjectError::Invalid(format!("{kind} asset is empty")));
    }
    Ok(bytes)
}
