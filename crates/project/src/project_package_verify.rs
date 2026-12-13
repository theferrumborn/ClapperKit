//! Streaming consistency verification for the declared-input package format.

use super::{
    MAGIC, MAGIC_V2, MAGIC_V3, MAX_EXTRA_FILES, MAX_MANIFEST, V2_SCOPE, V3_SCOPE,
    verify_recipe_source,
};
use crate::ProjectError;
use rve_scene::ResourceLimits;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs::OpenOptions, io::Read, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    role: String,
    id: String,
    path: String,
    bytes: u64,
    blake3: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format_version: u32,
    scope: String,
    scene_bytes: u64,
    scene_blake3: String,
    inputs: Vec<Input>,
}

/// Consistency report for the bytes read, not an authentication or restore claim.
#[derive(Debug, Serialize)]
pub struct DeclaredPackageReport {
    pub format: &'static str,
    pub bytes: u64,
    pub inputs: usize,
    pub scope: &'static str,
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

fn digest_ok(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn read_bounded(reader: &mut impl Read, bytes: u64, limit: u64) -> Result<Vec<u8>, ProjectError> {
    if bytes > limit {
        return Err(invalid("package field exceeds byte limit"));
    }
    let size = usize::try_from(bytes).map_err(|_| invalid("package field too large"))?;
    let mut value = Vec::new();
    value
        .try_reserve_exact(size)
        .map_err(|_| invalid("package allocation failed"))?;
    value.resize(size, 0);
    reader.read_exact(&mut value)?;
    Ok(value)
}

// Sinks receive the same bytes as the verifier; publication is the caller's responsibility.
pub(super) trait PackageSink {
    fn scene(&mut self, bytes: &[u8]) -> Result<(), ProjectError>;
    fn start_input(&mut self, path: &str) -> Result<(), ProjectError>;
    fn input_bytes(&mut self, bytes: &[u8]) -> Result<(), ProjectError>;
    fn managed_source(&mut self, hash: &str, bytes: &[u8]) -> Result<(), ProjectError>;
}

struct NullSink;
impl PackageSink for NullSink {
    fn scene(&mut self, _: &[u8]) -> Result<(), ProjectError> {
        Ok(())
    }
    fn start_input(&mut self, _: &str) -> Result<(), ProjectError> {
        Ok(())
    }
    fn input_bytes(&mut self, _: &[u8]) -> Result<(), ProjectError> {
        Ok(())
    }
    fn managed_source(&mut self, _: &str, _: &[u8]) -> Result<(), ProjectError> {
        Ok(())
    }
}

/// Verify manifest and all payloads from a single open file, without extracting.
///
/// `archive_byte_budget` limits the encoded file length, not all parser memory
/// or concurrent disk use. Input bytes are read sequentially and can be changed
/// concurrently by the file owner; the report describes the observed stream.
/// Hashes are not signatures and do not authenticate a package or its producer.
/// On Unix the final input component is opened without following a symlink;
/// equivalent path-race protection is not promised on other platforms.
pub fn verify_declared_inputs(
    path: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    cancelled: impl FnMut() -> bool,
) -> Result<DeclaredPackageReport, ProjectError> {
    verify_to_sink(path, limits, archive_byte_budget, cancelled, &mut NullSink)
}

pub(super) fn verify_to_sink(
    path: &Path,
    limits: &ResourceLimits,
    archive_byte_budget: u64,
    mut cancelled: impl FnMut() -> bool,
    sink: &mut impl PackageSink,
) -> Result<DeclaredPackageReport, ProjectError> {
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY);
    }
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > archive_byte_budget {
        return Err(invalid(
            "package must be a regular file within the byte budget",
        ));
    }
    let mut header = [0u8; 16];
    file.read_exact(&mut header)?;
    let version = if &header[..8] == MAGIC {
        1
    } else if &header[..8] == MAGIC_V2 {
        2
    } else if &header[..8] == MAGIC_V3 {
        3
    } else {
        return Err(invalid("invalid declared package magic"));
    };
    let manifest_len = u64::from_le_bytes(header[8..].try_into().expect("fixed header"));
    // Reject impossible lengths before reserving memory for the manifest.
    let manifest_end = 16u64
        .checked_add(manifest_len)
        .ok_or_else(|| invalid("package manifest length overflow"))?;
    if manifest_end > metadata.len() || manifest_end > archive_byte_budget {
        return Err(invalid("package manifest length exceeds file or budget"));
    }
    let manifest_bytes = read_bounded(&mut file, manifest_len, MAX_MANIFEST as u64)?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)?;
    if manifest.format_version != version
        || manifest.scope
            != match version {
                1 => "declared-scene-font-visual-audio-only",
                2 => V2_SCOPE,
                3 => V3_SCOPE,
                _ => unreachable!(),
            }
        || !digest_ok(&manifest.scene_blake3)
    {
        return Err(invalid("unsupported package manifest"));
    }
    let mut total = 16u64
        .checked_add(manifest_len)
        .and_then(|v| v.checked_add(manifest.scene_bytes))
        .ok_or_else(|| invalid("package size overflow"))?;
    for input in &manifest.inputs {
        total = total
            .checked_add(input.bytes)
            .ok_or_else(|| invalid("package size overflow"))?;
    }
    if total > archive_byte_budget || total != metadata.len() {
        return Err(invalid("package size does not match manifest or budget"));
    }
    let scene_bytes = read_bounded(&mut file, manifest.scene_bytes, limits.max_scene_bytes)?;
    if blake3::hash(&scene_bytes).to_hex().as_str() != manifest.scene_blake3 {
        return Err(invalid("scene payload digest mismatch"));
    }
    let scene = rve_scene::parse_scene_bytes_with_limit(&scene_bytes, limits.max_scene_bytes)
        .map_err(|_| invalid("invalid package scene"))?;
    scene
        .validate_with_limits(limits)
        .map_err(|_| invalid("package scene validation failed"))?;
    if version < 3 && (scene.authoring.is_some() || !scene.authoring_instances.is_empty()) {
        return Err(invalid(
            "managed authoring is not supported in declared packages",
        ));
    }
    sink.scene(&scene_bytes)?;
    let mut expected = BTreeMap::new();
    for font in &scene.fonts {
        // Normal scene inputs cannot claim the private recipe or cache namespace.
        if crate::contains_internal_component(Path::new(&font.path)) {
            return Err(invalid("declared package input uses reserved storage"));
        }
        expected.insert(("font", font.id.as_str()), font.path.as_str());
    }
    for visual in &scene.assets {
        if crate::contains_internal_component(Path::new(&visual.path)) {
            return Err(invalid("declared package input uses reserved storage"));
        }
        expected.insert(("visual", visual.id.as_str()), visual.path.as_str());
    }
    if let Some(audio) = &scene.audio {
        for asset in &audio.assets {
            if crate::contains_internal_component(Path::new(&asset.path)) {
                return Err(invalid("declared package input uses reserved storage"));
            }
            expected.insert(("audio", asset.id.as_str()), asset.path.as_str());
        }
    }
    let mut expected_recipes = std::collections::BTreeSet::new();
    if version == 3 {
        if let Some(receipt) = &scene.authoring {
            expected_recipes.insert(receipt.storage_hash.as_str());
        }
        expected_recipes.extend(
            scene
                .authoring_instances
                .iter()
                .map(|receipt| receipt.storage_hash.as_str()),
        );
    }
    let required = expected
        .len()
        .checked_add(expected_recipes.len())
        .ok_or_else(|| invalid("package input count overflow"))?;
    if (version == 1 && manifest.inputs.len() != required)
        || (version >= 2
            && (manifest.inputs.len() < required
                || manifest.inputs.len() - required > MAX_EXTRA_FILES))
    {
        return Err(invalid("package inputs do not match scene"));
    }
    let declared_paths = expected
        .values()
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    let mut seen_paths = BTreeMap::new();
    let mut prior: Option<(&str, &str)> = None;
    let mut buffer = [0u8; 65_536];
    for input in &manifest.inputs {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let key = (input.role.as_str(), input.id.as_str());
        let valid_entry = if version >= 2 && input.role == "extra" {
            input.id == input.path
                && rve_scene::safe_relative_path(&input.path)
                && !crate::contains_internal_component(Path::new(&input.path))
                && !input.path.eq_ignore_ascii_case("scene.json")
                && !declared_paths.contains(input.path.as_str())
        } else if version == 3 && input.role == "recipe" {
            digest_ok(&input.id)
                && input.blake3 == input.id
                && input.path == format!(".rve/recipes/{}.json", input.id)
                && expected_recipes.remove(input.id.as_str())
        } else {
            expected.remove(&key) == Some(input.path.as_str())
        };
        if prior.is_some_and(|p| p >= key) || !valid_entry || !digest_ok(&input.blake3) {
            return Err(invalid("package input manifest does not match scene"));
        }
        prior = Some(key);
        let identity = (input.bytes, input.blake3.as_str());
        if let Some(previous) = seen_paths.insert(input.path.as_str(), identity)
            && previous != identity
        {
            return Err(invalid("conflicting input snapshots for the same path"));
        }
        if input.role == "recipe" {
            let bytes = read_bounded(
                &mut file,
                input.bytes,
                crate::style::MAX_SOURCE_BYTES as u64,
            )?;
            verify_recipe_source(&scene, &input.id, &bytes, &mut cancelled)?;
            sink.managed_source(&input.id, &bytes)?;
            continue;
        }
        sink.start_input(&input.path)?;
        let mut remaining = input.bytes;
        let mut hash = blake3::Hasher::new();
        while remaining != 0 {
            if cancelled() {
                return Err(ProjectError::Cancelled);
            }
            let count = usize::try_from(remaining.min(buffer.len() as u64)).expect("bounded chunk");
            file.read_exact(&mut buffer[..count])?;
            hash.update(&buffer[..count]);
            sink.input_bytes(&buffer[..count])?;
            remaining -= count as u64;
        }
        if hash.finalize().to_hex().as_str() != input.blake3 {
            return Err(invalid("package input payload digest mismatch"));
        }
    }
    if !expected.is_empty() || !expected_recipes.is_empty() {
        return Err(invalid("package inputs do not match scene"));
    }
    let mut extra = [0u8; 1];
    if file.read(&mut extra)? != 0 {
        return Err(invalid("package has trailing bytes"));
    }
    if cancelled() {
        return Err(ProjectError::Cancelled);
    }
    Ok(DeclaredPackageReport {
        format: match version {
            1 => "RVEDECL1",
            2 => "RVEDECL2",
            3 => "RVEDECL3",
            _ => unreachable!(),
        },
        bytes: total,
        inputs: manifest.inputs.len(),
        scope: match version {
            1 => "declared-input-stream-consistency-v1",
            2 => "declared-input-and-explicit-extras-stream-consistency-v2",
            3 => "declared-input-extras-managed-sources-stream-consistency-v3",
            _ => unreachable!(),
        },
    })
}
