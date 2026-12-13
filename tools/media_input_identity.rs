//! Bounded file identity and a fresh private input snapshot for verification tools.
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

// Reports distinguish Unix file-id/no-follow checks from weaker metadata-only checks.
pub const ADMISSION_SCOPE: &str = if cfg!(unix) {
    "unix-nofollow-nonblock-file-id-v1"
} else {
    "metadata-only-without-path-race-guarantee-v1"
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub bytes: u64,
    pub blake3: String,
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    if a.len() != b.len() || a.modified().ok() != b.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        true
    }
}
fn open(path: &Path, max: u64) -> Result<(File, Metadata), String> {
    if max == 0 {
        return Err("input byte budget must be positive".into());
    }
    let before = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !before.is_file() || before.file_type().is_symlink() || before.len() > max {
        return Err("input must be a bounded regular file without a final symlink".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A substituted FIFO must not block, and a substituted symlink must not be followed.
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|e| e.to_string())?;
    let after = file.metadata().map_err(|e| e.to_string())?;
    if !after.is_file() || !same(&before, &after) {
        return Err("input changed while opening".into());
    }
    Ok((file, after))
}
fn unchanged(path: &Path, file: &File, before: &Metadata) -> Result<(), String> {
    let now = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !now.is_file()
        || now.file_type().is_symlink()
        || !same(before, &now)
        || !same(before, &file.metadata().map_err(|e| e.to_string())?)
    {
        return Err("input changed during verification".into());
    }
    Ok(())
}
fn copy_hash(
    reader: &mut File,
    mut output: Option<&mut File>,
    length: u64,
    max: u64,
) -> Result<Identity, String> {
    let limit = length
        .checked_add(1)
        .ok_or("input length overflow")?
        .min(max);
    let mut limited = reader.take(limit);
    let mut bytes = 0u64;
    let mut hash = blake3::Hasher::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = limited.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        bytes = bytes.checked_add(n as u64).ok_or("input length overflow")?;
        if let Some(writer) = &mut output {
            writer.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        }
        hash.update(&buffer[..n]);
    }
    if bytes != length {
        return Err("input length changed while reading".into());
    }
    Ok(Identity {
        bytes,
        blake3: hash.finalize().to_hex().to_string(),
    })
}
pub fn hash_file(path: &Path, max: u64) -> Result<Identity, String> {
    let (mut file, before) = open(path, max)?;
    let identity = copy_hash(&mut file, None, before.len(), max)?;
    unchanged(path, &file, &before)?;
    Ok(identity)
}

fn payload_name(source: &Path) -> String {
    // AVFoundation may select its demuxer using the local URL suffix. Preserve
    // only a bounded ASCII suffix, never an untrusted basename or path segment.
    match source.extension().and_then(|extension| extension.to_str()) {
        Some(extension)
            if (1..=16).contains(&extension.len())
                && extension.bytes().all(|byte| byte.is_ascii_alphanumeric()) =>
        {
            format!("input.{}", extension.to_ascii_lowercase())
        }
        _ => "input.media".into(),
    }
}

#[allow(dead_code)]
pub struct InputSnapshot {
    pub path: PathBuf,
    pub identity: Identity,
    directory: PathBuf,
    owned_payload: bool,
}
impl InputSnapshot {
    #[allow(dead_code)]
    pub fn capture(source: &Path, directory: &Path, max: u64) -> Result<Self, String> {
        if !directory.is_absolute() {
            return Err("snapshot directory must be absolute and fresh".into());
        }
        let (mut input, before) = open(source, max)?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        // Exclusive directory creation installs ownership; existing paths are never cleaned.
        builder
            .create(directory)
            .map_err(|e| format!("create fresh snapshot directory: {e}"))?;
        let mut snapshot = Self {
            path: directory.join(payload_name(source)),
            directory: directory.to_owned(),
            owned_payload: false,
            identity: Identity {
                bytes: 0,
                blake3: String::new(),
            },
        };
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&snapshot.path).map_err(|e| e.to_string())?;
        snapshot.owned_payload = true;
        snapshot.identity = copy_hash(&mut input, Some(&mut output), before.len(), max)?;
        unchanged(source, &input, &before)?;
        output.sync_all().map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            // Windows readonly files require different deletion semantics; native decoding
            // currently runs on macOS, so only Unix captures use this extra restriction.
            let mut permissions = output.metadata().map_err(|e| e.to_string())?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&snapshot.path, permissions).map_err(|e| e.to_string())?;
        }
        drop(output);
        Ok(snapshot)
    }
    #[allow(dead_code)]
    pub fn validate_after_decode(&self) -> Result<(), String> {
        // This detects ordinary staging mutation, not an adversary with the same privileges.
        if hash_file(&self.path, self.identity.bytes.max(1))? != self.identity {
            return Err("snapshot changed during decode".into());
        }
        Ok(())
    }
}
impl Drop for InputSnapshot {
    fn drop(&mut self) {
        // Never recursively remove a directory which could contain unrelated injected files.
        if self.owned_payload {
            let _ = fs::remove_file(&self.path);
        }
        let _ = fs::remove_dir(&self.directory);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
            fs::create_dir_all(&parent).unwrap();
            let path = parent.join(format!(
                "media-identity-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn snapshot_is_bounded_isolated_and_removed_without_overwriting_existing_directories() {
        let root = Scratch::new();
        let source = root.0.join("source.mp4");
        fs::write(&source, b"retained media").unwrap();
        let directory = root.0.join("capture");
        assert!(InputSnapshot::capture(&source, &directory, 13).is_err());
        assert!(!directory.exists());
        let snapshot = InputSnapshot::capture(&source, &directory, 14).unwrap();
        assert_eq!(snapshot.path.file_name().unwrap(), "input.mp4");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(&snapshot.path).unwrap().permissions().mode() & 0o777,
                0o400
            );
        }
        assert_eq!(snapshot.identity, hash_file(&source, 14).unwrap());
        fs::write(&source, b"changed source").unwrap();
        assert_eq!(fs::read(&snapshot.path).unwrap(), b"retained media");
        snapshot.validate_after_decode().unwrap();
        assert!(InputSnapshot::capture(&source, &directory, 14).is_err());
        drop(snapshot);
        assert!(!directory.exists());
    }
    #[cfg(unix)]
    #[test]
    fn final_source_symlink_is_rejected_before_creating_stage() {
        use std::os::unix::fs::symlink;
        let root = Scratch::new();
        let source = root.0.join("source");
        fs::write(&source, b"data").unwrap();
        let link = root.0.join("link");
        symlink(&source, &link).unwrap();
        let stage = root.0.join("stage");
        assert!(hash_file(&link, 4).is_err());
        assert!(InputSnapshot::capture(&link, &stage, 4).is_err());
        assert!(!stage.exists());
    }
    #[test]
    fn payload_suffix_is_bounded_ascii_and_does_not_copy_the_source_basename() {
        for (source, expected) in [
            ("arbitrary-user-name.MP4", "input.mp4"),
            ("movie.mov", "input.mov"),
            ("video.1234567890123456", "input.1234567890123456"),
            ("video.12345678901234567", "input.media"),
            ("video.mp4:stream", "input.media"),
            ("video.mp4 ", "input.media"),
            ("video.mṕ4", "input.media"),
            ("video.", "input.media"),
            ("video", "input.media"),
            ("movie.mp4/child", "input.media"),
        ] {
            assert_eq!(payload_name(Path::new(source)), expected);
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let path = Path::new(std::ffi::OsStr::from_bytes(b"video.\xffmp4"));
            assert_eq!(payload_name(path), "input.media");
        }
    }
}
