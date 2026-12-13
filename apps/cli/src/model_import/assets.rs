//! Publish content-addressed native texture sidecars before their scene.
use rve_render::RendererInputs;
use rve_scene::{AssetKind, ResourceLimits, Scene};
use std::{
    collections::BTreeMap,
    error::Error,
    fs::{self, File, Metadata, OpenOptions},
    io::Read,
    path::Path,
    sync::Arc,
};

/// Stable, portable basename derived from the exact encoded PNG bytes.
pub(super) fn texture_path(bytes: &[u8]) -> String {
    format!("rve-model-{}.png", blake3::hash(bytes).to_hex())
}

fn destination_is_absent(path: &Path) -> Result<(), Box<dyn Error>> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err("model scene destination already exists".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn same_identity(first: &Metadata, second: &Metadata) -> bool {
    if first.len() != second.len() || first.modified().ok() != second.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        first.dev() == second.dev() && first.ino() == second.ino()
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn open_regular(path: &Path, before: &Metadata) -> Result<File, Box<dyn Error>> {
    if !before.file_type().is_file() {
        return Err("model dependency must be a regular file".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Do not follow a replacement symlink or block on a raced FIFO.
        let flags = nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK;
        #[cfg(not(target_os = "redox"))]
        let flags = flags | nix::libc::O_NOCTTY;
        options.custom_flags(flags);
    }
    let file = options.open(path)?;
    if !same_identity(before, &file.metadata()?) {
        return Err("model dependency changed while opening".into());
    }
    Ok(file)
}

fn check_unchanged(path: &Path, before: &Metadata, file: &File) -> Result<(), Box<dyn Error>> {
    let after = fs::symlink_metadata(path)?;
    if !after.file_type().is_file()
        || !same_identity(before, &file.metadata()?)
        || !same_identity(before, &after)
    {
        return Err("model dependency changed during capture".into());
    }
    Ok(())
}

pub(super) fn verified_existing(path: &Path, expected: &[u8]) -> Result<bool, Box<dyn Error>> {
    let before = match fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if before.len() != expected.len() as u64 {
        return Err("existing model asset length differs from expected".into());
    }
    let mut file = open_regular(path, &before)?;
    let mut position = 0usize;
    let mut block = [0u8; 16_384];
    loop {
        let read = file.read(&mut block)?;
        if read == 0 {
            break;
        }
        let end = position
            .checked_add(read)
            .ok_or("model asset length overflow")?;
        if end > expected.len() || block[..read] != expected[position..end] {
            return Err("existing model asset bytes differ from the expected content".into());
        }
        position = end;
    }
    check_unchanged(path, &before, &file)?;
    if position != expected.len() {
        return Err("model asset length changed while checking".into());
    }
    Ok(true)
}

/// Publish one admitted GLB before the exclusive scene, sharing an exact existing source.
pub(super) fn publish_linked(
    scene: &Scene,
    output: &Path,
    source: &[u8],
) -> Result<bool, Box<dyn Error>> {
    rve_project::validate(scene)?;
    if !scene.fonts.is_empty() || scene.audio.is_some() || scene.assets.len() != 1 {
        return Err("linked model scene must contain only its GLB source".into());
    }
    let asset = &scene.assets[0];
    let expected_path = format!("rve-model-{}.glb", blake3::hash(source).to_hex());
    if asset.kind != AssetKind::Glb || asset.path != expected_path {
        return Err("linked source declaration does not match its content address".into());
    }
    if rve_project::contains_internal_component(output) {
        return Err("model output uses reserved engine storage".into());
    }
    let parent = output
        .parent()
        .filter(|part| !part.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = fs::canonicalize(parent)?;
    if !root.is_dir() || rve_project::contains_internal_component(&root) {
        return Err("model output parent is invalid or reserved".into());
    }
    let output = root.join(output.file_name().ok_or("model output needs a filename")?);
    if output
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&asset.path))
    {
        return Err("model scene and GLB destinations collide".into());
    }
    destination_is_absent(&output)?;
    let scene_bytes = super::super::scene_file_bytes(scene)?;
    rve_scene::parse_scene_bytes(&scene_bytes)?;
    let target = root.join(&asset.path);
    let reused = if verified_existing(&target, source)? {
        true
    } else {
        match rve_project::atomic_write_new(&target, source) {
            Ok(()) => false,
            Err(_) if verified_existing(&target, source)? => true,
            Err(error) => return Err(error.into()),
        }
    };
    if !verified_existing(&target, source)? {
        return Err("linked model disappeared before scene publication".into());
    }
    // An immutable source may be reused concurrently; never remove it after a scene-write failure.
    rve_project::atomic_write_new(&output, &scene_bytes)?;
    Ok(reused)
}

/// Validate and publish all immutable sidecars, then atomically create the scene.
pub(super) fn publish(
    scene: &Scene,
    output: &Path,
    pngs: &[(&str, &[u8])],
) -> Result<(), Box<dyn Error>> {
    let limits = ResourceLimits::default();
    rve_project::validate(scene)?;
    if !scene.fonts.is_empty() || scene.audio.is_some() {
        return Err("model scene cannot depend on external fonts or audio".into());
    }
    if rve_project::contains_internal_component(output) {
        return Err("model output uses reserved engine storage".into());
    }
    let parent = output
        .parent()
        .filter(|part| !part.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = fs::canonicalize(parent)?;
    if !root.is_dir() || rve_project::contains_internal_component(&root) {
        return Err("model output parent is invalid or reserved".into());
    }
    let output = root.join(output.file_name().ok_or("model output needs a filename")?);
    destination_is_absent(&output)?;
    let scene_bytes = super::super::scene_file_bytes(scene)?;
    // Verify the exact persisted wire before publishing any dependent sidecar.
    rve_scene::parse_scene_bytes(&scene_bytes)?;

    let mut by_id = BTreeMap::new();
    for (id, bytes) in pngs {
        if by_id.insert(*id, *bytes).is_some() {
            return Err("duplicate model texture asset ID".into());
        }
    }
    if scene.assets.len() != by_id.len() {
        return Err("model scene assets do not match supplied textures".into());
    }
    let mut total = 0u64;
    let mut paths: BTreeMap<String, &[u8]> = BTreeMap::new();
    let mut inputs = RendererInputs::default();
    // Validate declarations and capture exactly the byte slices that will be published.
    let mut captured: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
    for asset in &scene.assets {
        let bytes = *by_id
            .get(asset.id.as_str())
            .ok_or("missing model texture bytes")?;
        if asset.kind != AssetKind::Png || asset.path != texture_path(bytes) {
            return Err(
                "model texture declaration does not match its content-addressed PNG".into(),
            );
        }
        if bytes.len() as u64 > limits.max_asset_bytes {
            return Err("model texture exceeds the per-asset byte limit".into());
        }
        total = total
            .checked_add(bytes.len() as u64)
            .ok_or("model texture aggregate overflow")?;
        if total > limits.max_total_asset_bytes {
            return Err("model textures exceed the aggregate asset byte limit".into());
        }
        if output
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&asset.path))
        {
            return Err("model scene and texture destinations collide".into());
        }
        if let Some(previous) = paths.insert(asset.path.clone(), bytes)
            && previous != bytes
        {
            return Err("model texture content address collision".into());
        }
        // All sidecars must be valid PNG files, including declared but unused assets.
        rve_graphics::rasterize_png(bytes, &rve_graphics::PngLimits::default())?;
        let snapshot = captured
            .entry(asset.path.clone())
            .or_insert_with(|| Arc::from(bytes));
        inputs
            .asset_bytes
            .insert(asset.id.clone(), Arc::clone(snapshot));
    }
    rve_project::validate_native_texture_inputs(scene, &inputs)?;
    // Detect every existing-file mismatch before creating the first sidecar.
    for (name, bytes) in &paths {
        let _ = verified_existing(&root.join(name), bytes)?;
    }
    destination_is_absent(&output)?;
    for (name, bytes) in &paths {
        let path = root.join(name);
        if !verified_existing(&path, bytes)?
            && let Err(error) = rve_project::atomic_write_new(&path, bytes)
        {
            // Another importer may have published the same immutable blob concurrently.
            if !verified_existing(&path, bytes)? {
                return Err(error.into());
            }
        }
    }
    // Recheck all dependencies immediately before publishing the authoritative scene.
    for (name, bytes) in &paths {
        if !verified_existing(&root.join(name), bytes)? {
            return Err("model texture disappeared before scene publication".into());
        }
    }
    rve_project::atomic_write_new(&output, &scene_bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);
    const SCENE: &[u8] = include_bytes!("../../../../examples/native3d-textured/scene.json");
    const PNG: &[u8] = include_bytes!("../../../../examples/native3d-textured/pattern.png");
    const SECOND_PNG: &[u8] = include_bytes!(
        "../../../../examples/handoff-visual/goldens/anchor/quarter-turns/frame-000000.png"
    );

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
            let path = root.join(format!(
                "model-texture-publication-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn scene(&self, bytes: &[u8]) -> Scene {
            let mut scene = rve_scene::parse_scene_bytes(SCENE).unwrap();
            scene.schema_version = rve_scene::SCHEMA_VERSION;
            scene.assets[0].path = texture_path(bytes);
            scene
        }
        fn output(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            // The test owns this freshly created directory and no other files.
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn same_content_is_reused_and_existing_scene_is_never_overwritten() {
        let fixture = Fixture::new();
        let scene = fixture.scene(PNG);
        let first = fixture.output("first.json");
        publish(&scene, &first, &[("pattern", PNG)]).unwrap();
        let texture = fixture.output(&texture_path(PNG));
        assert_eq!(fs::read(&texture).unwrap(), PNG);
        let original = fs::read(&first).unwrap();

        let second = fixture.output("second.json");
        publish(&scene, &second, &[("pattern", PNG)]).unwrap();
        assert_eq!(fs::read(&texture).unwrap(), PNG);
        assert_eq!(fs::read(&first).unwrap(), original);
        assert!(publish(&scene, &first, &[("pattern", PNG)]).is_err());
        assert_eq!(fs::read(&first).unwrap(), original);
    }

    #[test]
    fn mismatched_or_invalid_texture_never_publishes_scene_or_other_sidecars() {
        let fixture = Fixture::new();
        let scene = fixture.scene(PNG);
        let output = fixture.output("model.json");
        let texture = fixture.output(&texture_path(PNG));
        fs::write(&texture, b"not the original").unwrap();
        assert!(publish(&scene, &output, &[("pattern", PNG)]).is_err());
        assert!(!output.exists());
        assert_eq!(fs::read(&texture).unwrap(), b"not the original");

        let invalid = b"not a png";
        let scene = fixture.scene(invalid);
        assert!(publish(&scene, &output, &[("pattern", invalid)]).is_err());
        assert!(!output.exists());
        assert!(!fixture.output(&texture_path(invalid)).exists());
    }

    #[test]
    fn all_existing_collisions_are_checked_before_any_sidecar_is_created() {
        let fixture = Fixture::new();
        let mut scene = fixture.scene(PNG);
        scene.assets.push(rve_scene::Asset {
            id: "other".into(),
            kind: AssetKind::Png,
            path: texture_path(SECOND_PNG),
        });
        let first = texture_path(PNG);
        let second = texture_path(SECOND_PNG);
        let (unwritten, conflict) = if first < second {
            (&first, &second)
        } else {
            (&second, &first)
        };
        fs::write(fixture.output(conflict), b"conflicting data").unwrap();
        let output = fixture.output("model.json");
        assert!(publish(&scene, &output, &[("pattern", PNG), ("other", SECOND_PNG)]).is_err());
        assert!(!fixture.output(unwritten).exists());
        assert!(!output.exists());
        assert_eq!(
            fs::read(fixture.output(conflict)).unwrap(),
            b"conflicting data"
        );
    }

    #[cfg(unix)]
    #[test]
    fn matching_texture_symlink_is_never_followed_or_replaced() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let target = fixture.output("source.png");
        fs::write(&target, PNG).unwrap();
        let alias = fixture.output(&texture_path(PNG));
        symlink(&target, &alias).unwrap();
        let scene = fixture.scene(PNG);
        let output = fixture.output("model.json");
        assert!(publish(&scene, &output, &[("pattern", PNG)]).is_err());
        assert!(!output.exists());
        assert!(
            fs::symlink_metadata(&alias)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(target).unwrap(), PNG);
    }
}
