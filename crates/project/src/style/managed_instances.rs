//! Isolated recipe instances: Scene18 and later attach, verification and recomposition.
//!
//! This core prepares documents only; callers own source persistence, captured
//! asset bytes, writer leases, optimistic hashes and atomic publication.
//! A v1 instance requires an exact canvas, frame clock, duration and output
//! configuration match. Scene18 requires the host's complete ordered font list;
//! Scene19 preserves independent ordered font scopes. Silent sources leave host audio alone.
//! The owned root is an isolated composition: host camera/compositing affects
//! it, and backend rounding may differ from a standalone root render. This API
//! does not attest standalone pixel parity or external asset byte identity.
use super::{
    ColorExpr, MAX_SOURCE_BYTES, ManagedRecipeError, RecipeNode, RecipeSourceEnvelope,
    compile_managed_scene,
};
use rve_scene::{AuthoringInstance, Composition, Content, Layer, ResourceLimits, Scene, Transform};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ManagedInstanceError {
    #[error(transparent)]
    Recipe(#[from] ManagedRecipeError),
    #[error("instance ownership conflict: {0}")]
    Conflict(&'static str),
    #[error("invalid instance scene or serialization exceeds its byte budget")]
    InvalidScene,
}

/// A verified theme edit prepared without writing a scene or source file.
pub struct PreparedInstanceTheme {
    pub scene: Scene,
    pub source: RecipeSourceEnvelope,
    pub storage_hash: String,
}

fn referenced_theme_tokens(source: &RecipeSourceEnvelope) -> BTreeSet<&str> {
    fn color<'a>(expression: &'a ColorExpr, tokens: &mut BTreeSet<&'a str>) {
        if let ColorExpr::Token { name } = expression {
            tokens.insert(name);
        }
    }
    fn nodes<'a>(values: &'a [RecipeNode], tokens: &mut BTreeSet<&'a str>) {
        for node in values {
            match node {
                RecipeNode::Layer { layer } => color(&layer.color, tokens),
                RecipeNode::Group {
                    nodes: children, ..
                }
                | RecipeNode::ForEach {
                    nodes: children, ..
                } => nodes(children, tokens),
                RecipeNode::BarChart { color: value, .. } => color(value, tokens),
            }
        }
    }
    // The source was compiled and bounded before this traversal, including dormant branches.
    let mut tokens = BTreeSet::new();
    color(&source.recipe.definition.background, &mut tokens);
    nodes(&source.recipe.definition.nodes, &mut tokens);
    tokens
}

struct Bounded(Vec<u8>, usize);
impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.1.saturating_sub(self.0.len()) {
            return Err(io::Error::other("instance serialization limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encoded<T: Serialize>(value: &T) -> Result<Vec<u8>, ManagedInstanceError> {
    let max = usize::try_from(ResourceLimits::default().max_scene_bytes)
        .map_err(|_| ManagedInstanceError::InvalidScene)?;
    let mut writer = Bounded(Vec::new(), max);
    serde_json::to_writer(&mut writer, value).map_err(|_| ManagedInstanceError::InvalidScene)?;
    Ok(writer.0)
}
fn same<T: Serialize>(a: &T, b: &T) -> Result<bool, ManagedInstanceError> {
    // Comparing wire bytes catches signed-zero changes that PartialEq would miss.
    Ok(encoded(a)? == encoded(b)?)
}
fn derived_id(instance: &str, domain: &[u8]) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(domain);
    hash.update(&(instance.len() as u64).to_le_bytes());
    hash.update(instance.as_bytes());
    format!("rve.{}", hash.finalize().to_hex())
}
fn default_owner(id: String, composition: String) -> Layer {
    Layer {
        // Managed owners preserve legacy text placement unless a later source compiler owns it.
        text_layout: None,
        id,
        content: Content::Composition { composition },
        color: [1.0; 4],
        transform: Transform::default(),
        animations: vec![],
        start_frame: 0,
        end_frame: None,
        gradient: None,
        mask: None,
        effects: vec![],
        timeline: None,
        motion_path: None,
        depth: None,
        text_motion: None,
        karaoke: None,
        rig_attachment: None,
        rig_playback: None,
        backdrop: None,
        geometry: None,
        sampling: None,
        audio_driver: None,
        clip_clock: None,
    }
}
struct Built {
    owner: Layer,
    compositions: Vec<Composition>,
    instance: AuthoringInstance,
    fonts: Vec<rve_scene::FontAsset>,
    assets: Vec<rve_scene::Asset>,
}
fn build(
    host: &Scene,
    source: &RecipeSourceEnvelope,
    hash: &str,
) -> Result<Built, ManagedInstanceError> {
    build_for_host(host, source, hash, false)
}

fn build_for_host(
    host: &Scene,
    source: &RecipeSourceEnvelope,
    hash: &str,
    allow_modern: bool,
) -> Result<Built, ManagedInstanceError> {
    // Later scene content stays outside the frozen Compiler1 owned graph.
    if !(matches!(host.schema_version, 18..=22)
        || (allow_modern && (23..=rve_scene::SCHEMA_VERSION).contains(&host.schema_version)))
        || host.authoring.is_some()
    {
        return Err(ManagedInstanceError::Conflict(if allow_modern {
            "operation requires Scene18 through the current version without whole-scene ownership"
        } else {
            "host requires Scene18 through Scene22 without whole-scene ownership"
        }));
    }
    let mut generated = compile_managed_scene(source, hash)?;
    let receipt = generated
        .authoring
        .take()
        .ok_or(ManagedInstanceError::InvalidScene)?;
    if host.schema_version >= 19 {
        namespace_fonts(&mut generated, &receipt.instance_id)?;
    }
    // Keep the host's global clock, canvas, output and any authored audio intact.
    if (host.width, host.height, host.fps, host.duration_frames)
        != (
            generated.width,
            generated.height,
            generated.fps,
            generated.duration_frames,
        )
        || !same(&host.output, &generated.output)?
        || (generated.audio.is_some() && !same(&host.audio, &generated.audio)?)
    {
        return Err(ManagedInstanceError::Conflict(
            "incompatible host canvas, timebase, duration, output or required audio",
        ));
    }
    let owner_id = derived_id(&receipt.instance_id, b"rve-instance-owner-v1\0");
    let root_id = derived_id(&receipt.instance_id, b"rve-instance-root-v1\0");
    let owner = default_owner(owner_id.clone(), root_id.clone());
    // Every nested definition resolves against the host root seed, not its parent seed.
    let seed_delta = host.seed ^ generated.seed;
    for composition in &mut generated.compositions {
        composition.seed ^= seed_delta;
    }
    let root = Composition {
        id: root_id.clone(),
        width: generated.width,
        height: generated.height,
        duration_frames: generated.duration_frames,
        seed: seed_delta,
        background: generated.background,
        // A scoped wrapper keeps the source database order independently of the host.
        font_scope: (host.schema_version >= 19)
            .then(|| generated.fonts.iter().map(|font| font.id.clone()).collect()),
        layers: generated.layers,
        camera: generated.camera,
        rig: generated.rig,
        pixel_canvas: None,
    };
    let mut compositions = vec![root];
    compositions.extend(generated.compositions);
    let composition_ids: Vec<_> = compositions.iter().map(|c| c.id.clone()).collect();
    let mut digest = blake3::Hasher::new();
    digest.update(b"rve-owned-subtree-v1\0");
    digest.update(&encoded(&(&owner, &compositions))?);
    let instance = AuthoringInstance {
        version: 1,
        recipe_id: receipt.recipe_id,
        recipe_revision: receipt.recipe_revision,
        instance_id: receipt.instance_id,
        compiler_version: receipt.compiler_version,
        storage_hash: receipt.storage_hash,
        compiler_source_hash: receipt.compiler_source_hash,
        compiler_generated_digest: receipt.compiler_generated_digest,
        subtree_digest: digest.finalize().to_hex().to_string(),
        owner_layer_id: owner_id,
        root_composition_id: root_id,
        composition_ids,
        bindings: receipt.bindings,
    };
    Ok(Built {
        owner,
        compositions,
        instance,
        fonts: generated.fonts,
        assets: generated.assets,
    })
}
fn check_dependencies(host: &mut Scene, built: &Built) -> Result<(), ManagedInstanceError> {
    // Font fallback sees the entire ordered root font database. Adding or removing
    // even an unreferenced face can change unrelated and instance text rendering.
    if host.schema_version >= 19 {
        merge_scoped_fonts(host, &built.fonts)?;
    } else if host.fonts != built.fonts {
        return Err(ManagedInstanceError::Conflict(
            "ordered host font set differs from the recipe font set",
        ));
    }
    for asset in &built.assets {
        match host.assets.iter().find(|entry| entry.id == asset.id) {
            Some(existing) if existing != asset => {
                return Err(ManagedInstanceError::Conflict(
                    "asset ID has a different descriptor",
                ));
            }
            Some(_) => {}
            None => host.assets.push(asset.clone()),
        }
    }
    Ok(())
}

fn merge_scoped_fonts(
    host: &mut Scene,
    fonts: &[rve_scene::FontAsset],
) -> Result<(), ManagedInstanceError> {
    // Freeze the old root database before extending the shared declaration pool.
    if host.font_scope.is_none() {
        host.font_scope = Some(host.fonts.iter().map(|font| font.id.clone()).collect());
    }
    for font in fonts {
        match host.fonts.iter().find(|entry| entry.id == font.id) {
            Some(existing) if existing != font => {
                return Err(ManagedInstanceError::Conflict("derived font ID collision"));
            }
            Some(_) => {}
            None => host.fonts.push(font.clone()),
        }
    }
    Ok(())
}

fn namespace_fonts(scene: &mut Scene, instance: &str) -> Result<(), ManagedInstanceError> {
    let mut mapping = BTreeMap::new();
    for font in &mut scene.fonts {
        let source = font.id.clone();
        let descriptor = encoded(font)?;
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-instance-font-v1\0");
        for bytes in [
            instance.as_bytes(),
            source.as_bytes(),
            descriptor.as_slice(),
        ] {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        font.id = format!("rve.{}", hash.finalize().to_hex());
        if mapping.insert(source, font.id.clone()).is_some() {
            return Err(ManagedInstanceError::InvalidScene);
        }
    }
    let scope: Vec<String> = scene.fonts.iter().map(|font| font.id.clone()).collect();
    fn remap(
        content: &mut Content,
        mapping: &BTreeMap<String, String>,
    ) -> Result<(), ManagedInstanceError> {
        let font = match content {
            Content::Text { font, .. } => font,
            Content::GlyphField { field } => &mut field.glyph.font,
            _ => return Ok(()),
        };
        *font = mapping
            .get(font)
            .cloned()
            .ok_or(ManagedInstanceError::InvalidScene)?;
        Ok(())
    }
    fn layers(
        layers: &mut [Layer],
        mapping: &BTreeMap<String, String>,
    ) -> Result<(), ManagedInstanceError> {
        for layer in layers {
            remap(&mut layer.content, mapping)?;
            if let Some(mask) = &mut layer.mask {
                remap(&mut mask.content, mapping)?;
            }
        }
        Ok(())
    }
    // Visit all definitions, including dormant ones, before ownership is hashed.
    layers(&mut scene.layers, &mapping)?;
    for composition in &mut scene.compositions {
        layers(&mut composition.layers, &mapping)?;
        composition.font_scope = Some(scope.clone());
    }
    Ok(())
}
fn check_collisions(host: &Scene, built: &Built) -> Result<(), ManagedInstanceError> {
    if host.layers.iter().any(|l| l.id == built.owner.id)
        || host
            .authoring_instances
            .iter()
            .any(|r| r.instance_id == built.instance.instance_id)
        || built
            .compositions
            .iter()
            .any(|c| host.compositions.iter().any(|existing| existing.id == c.id))
    {
        return Err(ManagedInstanceError::Conflict(
            "instance or generated ID already exists",
        ));
    }
    Ok(())
}
fn valid(scene: &Scene) -> Result<(), ManagedInstanceError> {
    scene
        .validate()
        .map_err(|_| ManagedInstanceError::InvalidScene)?;
    let _ = encoded(scene)?;
    Ok(())
}

fn persisted_stable(scene: &Scene) -> Result<(), ManagedInstanceError> {
    // Reject any owned or unrelated numeric drift after JSON publication and reopening.
    let before = encoded(scene)?;
    // Reopen Scene20 with its exact numeric byte policy, while older scenes
    // retain the original serde_json parsing semantics.
    let reread =
        rve_scene::parse_scene_bytes(&before).map_err(|_| ManagedInstanceError::InvalidScene)?;
    if before != encoded(&reread)? {
        return Err(ManagedInstanceError::Conflict(
            "scene values are not stable across JSON persistence",
        ));
    }
    Ok(())
}

/// Append one independently verified instance without changing unrelated host content.
pub fn attach_managed_instance(
    host: &Scene,
    source: &RecipeSourceEnvelope,
    hash: &str,
) -> Result<Scene, ManagedInstanceError> {
    valid(host)?;
    // Later host content is independent of the Compiler1 owned graph.
    let built = build_for_host(
        host,
        source,
        hash,
        (23..=rve_scene::SCHEMA_VERSION).contains(&host.schema_version),
    )?;
    check_collisions(host, &built)?;
    let mut next = host.clone();
    check_dependencies(&mut next, &built)?;
    next.layers.push(built.owner);
    next.compositions.extend(built.compositions);
    next.authoring_instances.push(built.instance);
    valid(&next)?;
    persisted_stable(&next)?;
    verify_managed_instance(&next, &source.recipe.request.instance_id, source, hash)?;
    Ok(next)
}
fn references_owned(layer: &Layer, ids: &BTreeSet<&str>) -> bool {
    matches!(&layer.content, Content::Composition { composition } if ids.contains(composition.as_str()))
        || layer.mask.as_ref().is_some_and(|mask| matches!(&mask.content, Content::Composition { composition } if ids.contains(composition.as_str())))
}
fn verify(
    host: &Scene,
    instance_id: &str,
    source: &RecipeSourceEnvelope,
    hash: &str,
) -> Result<(usize, Built), ManagedInstanceError> {
    let built = build(host, source, hash)?;
    verify_built(host, instance_id, built)
}

fn verify_built(
    host: &Scene,
    instance_id: &str,
    built: Built,
) -> Result<(usize, Built), ManagedInstanceError> {
    // A selected receipt must never redirect an operation to another instance's source.
    if built.instance.instance_id != instance_id {
        return Err(ManagedInstanceError::Conflict(
            "selected instance differs from source",
        ));
    }
    let position = host
        .authoring_instances
        .iter()
        .position(|item| item.instance_id == instance_id)
        .ok_or(ManagedInstanceError::Conflict("instance not found"))?;
    let record = &host.authoring_instances[position];
    if !same(record, &built.instance)? {
        return Err(ManagedInstanceError::Conflict("ownership metadata changed"));
    }
    let owner = host
        .layers
        .iter()
        .find(|l| l.id == record.owner_layer_id)
        .ok_or(ManagedInstanceError::Conflict("owned layer missing"))?;
    if !same(owner, &built.owner)? {
        return Err(ManagedInstanceError::Conflict("owned layer changed"));
    }
    for expected in &built.compositions {
        let actual = host
            .compositions
            .iter()
            .find(|c| c.id == expected.id)
            .ok_or(ManagedInstanceError::Conflict("owned composition missing"))?;
        if !same(actual, expected)? {
            return Err(ManagedInstanceError::Conflict("owned composition changed"));
        }
    }
    let mut dependencies = host.clone();
    check_dependencies(&mut dependencies, &built)?;
    // Missing source dependencies may not be silently restored during verification.
    if dependencies.fonts.len() != host.fonts.len()
        || dependencies.assets.len() != host.assets.len()
    {
        return Err(ManagedInstanceError::Conflict(
            "owned source dependency missing",
        ));
    }
    Ok((position, built))
}
/// Validate source, complete owned graph and all receipt data while allowing unrelated edits.
pub fn verify_managed_instance(
    host: &Scene,
    instance_id: &str,
    source: &RecipeSourceEnvelope,
    hash: &str,
) -> Result<(), ManagedInstanceError> {
    valid(host)?;
    // A modern host can contain independent video, texture, audio or source-region data.
    let built = build_for_host(
        host,
        source,
        hash,
        (23..=rve_scene::SCHEMA_VERSION).contains(&host.schema_version),
    )?;
    verify_built(host, instance_id, built).map(|_| ())
}

/// Verify an existing host for a root-audio-only transaction through the current version.
pub(crate) fn verify_managed_instance_for_audio_edit(
    host: &Scene,
    instance_id: &str,
    source: &RecipeSourceEnvelope,
    hash: &str,
) -> Result<(), ManagedInstanceError> {
    valid(host)?;
    // Audio edits use the same verified Compiler1 ownership boundary.
    let built = build_for_host(host, source, hash, true)?;
    verify_built(host, instance_id, built).map(|_| ())
}

/// Rebuild verified Scene18 instances under Scene19's isolated font scopes.
///
/// Each source/hash pair must correspond to exactly one existing receipt. This
/// prepares a scene only; callers remain responsible for captured input bytes,
/// writer leases and exclusive publication.
pub fn migrate_managed_instances_to_scene19(
    host: &Scene,
    sources: &[(RecipeSourceEnvelope, String)],
) -> Result<Scene, ManagedInstanceError> {
    valid(host)?;
    if host.schema_version != 18 || host.authoring.is_some() {
        return Err(ManagedInstanceError::Conflict(
            "instance migration requires Scene18 without whole-scene ownership",
        ));
    }
    if host.authoring_instances.is_empty() || sources.len() != host.authoring_instances.len() {
        return Err(ManagedInstanceError::Conflict(
            "every managed instance requires exactly one source",
        ));
    }
    let mut by_id = BTreeMap::new();
    for (source, hash) in sources {
        let id = source.recipe.request.instance_id.as_str();
        if by_id.insert(id, (source, hash.as_str())).is_some() {
            return Err(ManagedInstanceError::Conflict("duplicate instance source"));
        }
    }
    // Verify all old ownership and dependencies before constructing any replacement.
    let mut previous = Vec::with_capacity(host.authoring_instances.len());
    for receipt in &host.authoring_instances {
        let (source, hash) = by_id
            .get(receipt.instance_id.as_str())
            .copied()
            .ok_or(ManagedInstanceError::Conflict("instance source missing"))?;
        if hash != receipt.storage_hash {
            return Err(ManagedInstanceError::Conflict(
                "instance source hash differs",
            ));
        }
        let (_, built) = verify(host, &receipt.instance_id, source, hash)?;
        previous.push(built);
    }
    let mut next = host.clone();
    next.schema_version = 19;
    // Existing root and unscoped dormant definitions retain the old fallback order.
    next.font_scope = Some(host.fonts.iter().map(|font| font.id.clone()).collect());
    for old in &previous {
        let (source, hash) = by_id[old.instance.instance_id.as_str()];
        let replacement = build(&next, source, hash)?;
        // External references remain valid only when the whole identity list is unchanged.
        if !same(&old.owner, &replacement.owner)?
            || old.instance.composition_ids != replacement.instance.composition_ids
            || old.instance.owner_layer_id != replacement.instance.owner_layer_id
            || old.instance.root_composition_id != replacement.instance.root_composition_id
        {
            return Err(ManagedInstanceError::Conflict(
                "instance graph identity changed",
            ));
        }
        check_dependencies(&mut next, &replacement)?;
        for composition in replacement.compositions {
            let existing = next
                .compositions
                .iter_mut()
                .find(|item| item.id == composition.id)
                .ok_or(ManagedInstanceError::Conflict("owned composition missing"))?;
            // Replacement in place preserves manual ordering and references from other owners.
            *existing = composition;
        }
        let receipt = next
            .authoring_instances
            .iter_mut()
            .find(|item| item.instance_id == old.instance.instance_id)
            .ok_or(ManagedInstanceError::Conflict("instance receipt missing"))?;
        *receipt = replacement.instance;
    }
    valid(&next)?;
    persisted_stable(&next)?;
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id[receipt.instance_id.as_str()];
        verify(&next, &receipt.instance_id, source, hash)?;
    }
    Ok(next)
}

/// Upgrade verified managed instances to Scene21 without changing ownership receipts.
pub fn migrate_managed_instances_to_scene21(
    host: &Scene,
    sources: &[(RecipeSourceEnvelope, String)],
) -> Result<Scene, ManagedInstanceError> {
    valid(host)?;
    if !matches!(host.schema_version, 18..=20) || host.authoring.is_some() {
        return Err(ManagedInstanceError::Conflict(
            "instance migration requires Scene18 through Scene20",
        ));
    }
    let mut next = if host.schema_version == 18 {
        migrate_managed_instances_to_scene19(host, sources)?
    } else {
        host.clone()
    };
    if next.authoring_instances.is_empty() || sources.len() != next.authoring_instances.len() {
        return Err(ManagedInstanceError::Conflict(
            "every managed instance requires exactly one source",
        ));
    }
    let mut by_id = BTreeMap::new();
    for (source, hash) in sources {
        if by_id
            .insert(
                source.recipe.request.instance_id.as_str(),
                (source, hash.as_str()),
            )
            .is_some()
        {
            return Err(ManagedInstanceError::Conflict("duplicate instance source"));
        }
    }
    // Verify before and after the version-only transition; stale graphs cannot migrate.
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id
            .get(receipt.instance_id.as_str())
            .copied()
            .ok_or(ManagedInstanceError::Conflict("instance source missing"))?;
        if hash != receipt.storage_hash {
            return Err(ManagedInstanceError::Conflict(
                "instance source hash differs",
            ));
        }
        verify(&next, &receipt.instance_id, source, hash)?;
    }
    next.schema_version = 21;
    valid(&next)?;
    persisted_stable(&next)?;
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id[receipt.instance_id.as_str()];
        verify(&next, &receipt.instance_id, source, hash)?;
    }
    Ok(next)
}

/// Upgrade source-verified instances to Scene22 using the existing Scene18 font migration.
pub fn migrate_managed_instances_to_scene22(
    host: &Scene,
    sources: &[(RecipeSourceEnvelope, String)],
) -> Result<Scene, ManagedInstanceError> {
    valid(host)?;
    if !matches!(host.schema_version, 18..=21) || host.authoring.is_some() {
        return Err(ManagedInstanceError::Conflict(
            "instance migration requires Scene18 through Scene21",
        ));
    }
    // Scene18 must first preserve its original fallback semantics through the
    // established source-aware Scene19 migration. Later versions change only version.
    let mut next = if host.schema_version == 18 {
        migrate_managed_instances_to_scene19(host, sources)?
    } else {
        host.clone()
    };
    if next.authoring_instances.is_empty() || sources.len() != next.authoring_instances.len() {
        return Err(ManagedInstanceError::Conflict(
            "every managed instance requires exactly one source",
        ));
    }
    let mut by_id = BTreeMap::new();
    for (source, hash) in sources {
        if by_id
            .insert(
                source.recipe.request.instance_id.as_str(),
                (source, hash.as_str()),
            )
            .is_some()
        {
            return Err(ManagedInstanceError::Conflict("duplicate instance source"));
        }
    }
    // Source identity and stored bytes must authorize every instance before any transition.
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id
            .get(receipt.instance_id.as_str())
            .copied()
            .ok_or(ManagedInstanceError::Conflict("instance source missing"))?;
        if hash != receipt.storage_hash {
            return Err(ManagedInstanceError::Conflict(
                "instance source hash differs",
            ));
        }
        verify(&next, &receipt.instance_id, source, hash)?;
    }
    next.schema_version = 22;
    valid(&next)?;
    persisted_stable(&next)?;
    // Reverify after exact byte persistence; the version change cannot weaken ownership.
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id[receipt.instance_id.as_str()];
        verify(&next, &receipt.instance_id, source, hash)?;
    }
    Ok(next)
}

/// Upgrade verified instance-owned scenes to Scene23 without changing owned graphs.
pub fn migrate_managed_instances_to_scene23(
    host: &Scene,
    sources: &[(RecipeSourceEnvelope, String)],
) -> Result<Scene, ManagedInstanceError> {
    valid(host)?;
    if !matches!(host.schema_version, 18..=22) || host.authoring.is_some() {
        return Err(ManagedInstanceError::Conflict(
            "instance migration requires Scene18 through Scene22",
        ));
    }
    // Reuse the existing Scene18 font migration and source verification.
    let mut next = if host.schema_version < 22 {
        migrate_managed_instances_to_scene22(host, sources)?
    } else {
        host.clone()
    };
    if next.authoring_instances.is_empty() || sources.len() != next.authoring_instances.len() {
        return Err(ManagedInstanceError::Conflict(
            "every managed instance requires exactly one source",
        ));
    }
    let mut by_id = BTreeMap::new();
    for (source, hash) in sources {
        if by_id
            .insert(
                source.recipe.request.instance_id.as_str(),
                (source, hash.as_str()),
            )
            .is_some()
        {
            return Err(ManagedInstanceError::Conflict("duplicate instance source"));
        }
    }
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id
            .get(receipt.instance_id.as_str())
            .copied()
            .ok_or(ManagedInstanceError::Conflict("instance source missing"))?;
        if hash != receipt.storage_hash {
            return Err(ManagedInstanceError::Conflict(
                "instance source hash differs",
            ));
        }
        verify(&next, &receipt.instance_id, source, hash)?;
    }
    next.schema_version = 23;
    valid(&next)?;
    persisted_stable(&next)?;
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id[receipt.instance_id.as_str()];
        // Scene23 permits unrelated textures without granting attach or theme access.
        verify_managed_instance_for_audio_edit(&next, &receipt.instance_id, source, hash)?;
    }
    Ok(next)
}

/// Prepare a source-verified Scene28 upgrade without publishing scene or source files.
///
/// Every receipt needs its own canonical source/hash pair. Scene18 first follows
/// the existing font-scope migration; later transitions only change the version.
pub fn migrate_managed_instances_to_scene28(
    host: &Scene,
    sources: &[(RecipeSourceEnvelope, String)],
) -> Result<Scene, ManagedInstanceError> {
    valid(host)?;
    if !matches!(host.schema_version, 18..=27) || host.authoring.is_some() {
        return Err(ManagedInstanceError::Conflict(
            "instance migration requires Scene18 through Scene27 without whole-scene ownership",
        ));
    }
    // Version 18 needs namespaced fonts; use the established source-aware migration.
    let mut next = if host.schema_version <= 22 {
        migrate_managed_instances_to_scene23(host, sources)?
    } else {
        host.clone()
    };
    if next.authoring_instances.is_empty() || sources.len() != next.authoring_instances.len() {
        return Err(ManagedInstanceError::Conflict(
            "every managed instance requires exactly one source",
        ));
    }
    let mut by_id = BTreeMap::new();
    for (source, hash) in sources {
        if by_id
            .insert(
                source.recipe.request.instance_id.as_str(),
                (source, hash.as_str()),
            )
            .is_some()
        {
            return Err(ManagedInstanceError::Conflict("duplicate instance source"));
        }
    }
    // Verify every receipt against its source and complete owned graph before migration.
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id
            .get(receipt.instance_id.as_str())
            .copied()
            .ok_or(ManagedInstanceError::Conflict("instance source missing"))?;
        if hash != receipt.storage_hash {
            return Err(ManagedInstanceError::Conflict(
                "instance source hash differs",
            ));
        }
        verify_managed_instance(&next, &receipt.instance_id, source, hash)?;
    }
    next.schema_version = 28;
    valid(&next)?;
    persisted_stable(&next)?;
    // Reverify the Scene23-or-newer receipts unchanged after the exact-byte round trip.
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id[receipt.instance_id.as_str()];
        verify_managed_instance(&next, &receipt.instance_id, source, hash)?;
    }
    Ok(next)
}

/// Upgrade source-verified managed instances to the current scene version.
pub fn migrate_managed_instances_to_current(
    host: &Scene,
    sources: &[(RecipeSourceEnvelope, String)],
) -> Result<Scene, ManagedInstanceError> {
    // Scene18 requires the existing source-aware font-scope conversion first.
    let mut next = if host.schema_version < 28 {
        migrate_managed_instances_to_scene28(host, sources)?
    } else {
        host.clone()
    };
    valid(&next)?;
    if next.authoring.is_some()
        || next.authoring_instances.is_empty()
        || sources.len() != next.authoring_instances.len()
    {
        return Err(ManagedInstanceError::Conflict(
            "every managed instance requires exactly one source",
        ));
    }
    let mut by_id = BTreeMap::new();
    for (source, hash) in sources {
        if by_id
            .insert(
                source.recipe.request.instance_id.as_str(),
                (source, hash.as_str()),
            )
            .is_some()
        {
            return Err(ManagedInstanceError::Conflict("duplicate instance source"));
        }
    }
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id
            .get(receipt.instance_id.as_str())
            .copied()
            .ok_or(ManagedInstanceError::Conflict("instance source missing"))?;
        if hash != receipt.storage_hash {
            return Err(ManagedInstanceError::Conflict(
                "instance source hash differs",
            ));
        }
        verify_managed_instance(&next, &receipt.instance_id, source, hash)?;
    }
    next.schema_version = rve_scene::SCHEMA_VERSION;
    valid(&next)?;
    persisted_stable(&next)?;
    for receipt in &next.authoring_instances {
        let (source, hash) = by_id[receipt.instance_id.as_str()];
        verify_managed_instance(&next, &receipt.instance_id, source, hash)?;
    }
    Ok(next)
}

/// Replace just one owned graph at its current layer location; unrelated definitions stay ordered.
pub fn recompose_managed_instance(
    host: &Scene,
    instance_id: &str,
    old: &RecipeSourceEnvelope,
    old_hash: &str,
    new: &RecipeSourceEnvelope,
    new_hash: &str,
) -> Result<Scene, ManagedInstanceError> {
    valid(host)?;
    let modern = (23..=rve_scene::SCHEMA_VERSION).contains(&host.schema_version);
    let previous = build_for_host(host, old, old_hash, modern)?;
    let (receipt_index, previous) = verify_built(host, instance_id, previous)?;
    let replacement = build_for_host(host, new, new_hash, modern)?;
    if previous.instance.instance_id != replacement.instance.instance_id
        || previous.instance.recipe_id != replacement.instance.recipe_id
    {
        return Err(ManagedInstanceError::Conflict(
            "recipe or instance identity changed",
        ));
    }
    let old_ids: BTreeSet<&str> = previous
        .instance
        .composition_ids
        .iter()
        .map(String::as_str)
        .collect();
    if host
        .layers
        .iter()
        .filter(|layer| layer.id != previous.owner.id)
        .any(|layer| references_owned(layer, &old_ids))
        || host
            .compositions
            .iter()
            .filter(|comp| !old_ids.contains(comp.id.as_str()))
            .any(|comp| {
                comp.layers
                    .iter()
                    .any(|layer| references_owned(layer, &old_ids))
            })
    {
        return Err(ManagedInstanceError::Conflict(
            "outside content references owned compositions",
        ));
    }
    let mut next = host.clone();
    let owner_index = next
        .layers
        .iter()
        .position(|layer| layer.id == previous.owner.id)
        .ok_or(ManagedInstanceError::Conflict("owned layer missing"))?;
    let insertion = next
        .compositions
        .iter()
        .position(|comp| old_ids.contains(comp.id.as_str()))
        .ok_or(ManagedInstanceError::Conflict("owned compositions missing"))?;
    next.layers.remove(owner_index);
    next.compositions
        .retain(|comp| !old_ids.contains(comp.id.as_str()));
    next.authoring_instances.remove(receipt_index);
    check_collisions(&next, &replacement)?;
    check_dependencies(&mut next, &replacement)?;
    next.layers.insert(owner_index, replacement.owner);
    next.compositions
        .splice(insertion..insertion, replacement.compositions);
    next.authoring_instances
        .insert(receipt_index, replacement.instance);
    valid(&next)?;
    persisted_stable(&next)?;
    verify_managed_instance(&next, instance_id, new, new_hash)?;
    Ok(next)
}

/// Update existing RGBA tokens while retaining the verified recipe's other inputs.
pub fn prepare_instance_theme(
    host: &Scene,
    instance_id: &str,
    old: &RecipeSourceEnvelope,
    old_hash: &str,
    updates: &BTreeMap<String, [f32; 4]>,
) -> Result<PreparedInstanceTheme, ManagedInstanceError> {
    if updates.is_empty() || updates.len() > 64 {
        return Err(ManagedInstanceError::Conflict(
            "theme needs 1 to 64 existing tokens",
        ));
    }
    // Verify before cloning: an untrusted source cannot select a different owned instance.
    verify_managed_instance(host, instance_id, old, old_hash)?;
    let referenced = referenced_theme_tokens(old);
    for (name, color) in updates {
        if !old.recipe.request.theme.contains_key(name) || !referenced.contains(name.as_str()) {
            return Err(ManagedInstanceError::Conflict("unknown theme token"));
        }
        if color
            .iter()
            .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        {
            return Err(ManagedInstanceError::Conflict(
                "theme colors must be finite RGBA values in 0..=1",
            ));
        }
    }
    // Preserve even unrelated composition ordering when every stored channel is unchanged.
    if updates.iter().all(|(name, color)| {
        old.recipe.request.theme[name]
            .iter()
            .zip(color)
            .all(|(before, after)| before.to_bits() == after.to_bits())
    }) {
        persisted_stable(host)?;
        return Ok(PreparedInstanceTheme {
            scene: host.clone(),
            source: old.clone(),
            storage_hash: old_hash.to_owned(),
        });
    }
    let mut source = old.clone();
    for (name, color) in updates {
        // All keys were checked first; no new source token is introduced.
        let entry =
            source
                .recipe
                .request
                .theme
                .get_mut(name)
                .ok_or(ManagedInstanceError::Conflict(
                    "validated theme token disappeared",
                ))?;
        *entry = *color;
    }
    let mut output = Bounded(Vec::new(), MAX_SOURCE_BYTES);
    serde_json::to_writer(&mut output, &source).map_err(|_| ManagedInstanceError::InvalidScene)?;
    let storage_hash = blake3::hash(&output.0).to_hex().to_string();
    let scene =
        recompose_managed_instance(host, instance_id, old, old_hash, &source, &storage_hash)?;
    Ok(PreparedInstanceTheme {
        scene,
        source,
        storage_hash,
    })
}
/// Remove only the named receipt; pixels, layers, IDs and timeline remain untouched.
pub fn detach_managed_instance(
    host: &Scene,
    instance_id: &str,
) -> Result<Scene, ManagedInstanceError> {
    valid(host)?;
    let mut next = host.clone();
    let index = next
        .authoring_instances
        .iter()
        .position(|item| item.instance_id == instance_id)
        .ok_or(ManagedInstanceError::Conflict("instance not found"))?;
    next.authoring_instances.remove(index);
    valid(&next)?;
    persisted_stable(&next)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{RecipeBuild, RecipeDefinition, RecipeRequest};

    fn source(instance: &str) -> RecipeSourceEnvelope {
        let definition: RecipeDefinition =
            serde_json::from_str(include_str!("../../../../presets/recipes/held-ink-v1.json"))
                .unwrap();
        let mut request: RecipeRequest = serde_json::from_str(include_str!(
            "../../../../examples/held-ink-recipes/harbor.request.json"
        ))
        .unwrap();
        request.instance_id = instance.into();
        RecipeSourceEnvelope::compiler1(RecipeBuild {
            definition,
            request,
            timing: None,
            liquid_timing: None,
            liquid_timing_v2: None,
            boil: None,
        })
    }
    fn hash(source: &RecipeSourceEnvelope) -> String {
        blake3::hash(&serde_json::to_vec(source).unwrap())
            .to_hex()
            .to_string()
    }
    #[test]
    fn font_namespace_is_stable_and_descriptor_specific() {
        let input = source("harbor");
        let original = compile_managed_scene(&input, &hash(&input)).unwrap();
        let mut first = original.clone();
        let mut second = original.clone();
        namespace_fonts(&mut first, "harbor").unwrap();
        namespace_fonts(&mut second, "harbor").unwrap();
        assert_eq!(first.fonts, second.fonts);
        assert_ne!(first.fonts[0].id, original.fonts[0].id);
        // A replacement descriptor must not take ownership of an earlier declaration.
        second = original.clone();
        second.fonts[0].family.push_str(" changed");
        namespace_fonts(&mut second, "harbor").unwrap();
        assert_ne!(first.fonts[0].id, second.fonts[0].id);
        second = original;
        namespace_fonts(&mut second, "other-instance").unwrap();
        assert_ne!(first.fonts[0].id, second.fonts[0].id);
        for composition in &first.compositions {
            assert_eq!(
                composition.font_scope.as_ref().unwrap(),
                &first
                    .fonts
                    .iter()
                    .map(|font| font.id.clone())
                    .collect::<Vec<_>>()
            );
        }
    }
    #[test]
    fn current_migration_preserves_and_rechecks_instance_ownership() {
        let input = source("harbor");
        let digest = hash(&input);
        let sources = vec![(input.clone(), digest.clone())];
        let old = attach_managed_instance(&empty_host(&input), &input, &digest).unwrap();
        let migrated = migrate_managed_instances_to_current(&old, &sources).unwrap();
        assert_eq!(migrated.schema_version, rve_scene::SCHEMA_VERSION);
        verify_managed_instance(&migrated, "harbor", &input, &digest).unwrap();
        let replacement =
            recompose_managed_instance(&migrated, "harbor", &input, &digest, &input, &digest)
                .unwrap();
        assert_eq!(replacement.schema_version, rve_scene::SCHEMA_VERSION);
        let mut tampered = migrated.clone();
        tampered.authoring_instances[0].storage_hash = "0".repeat(64);
        assert!(migrate_managed_instances_to_current(&tampered, &sources).is_err());
    }

    #[test]
    fn scoped_merge_freezes_host_order_and_retains_prior_declarations() {
        let input = source("harbor");
        let mut host = empty_host(&input);
        let mut fallback = host.fonts[0].clone();
        fallback.id = "host-fallback".into();
        host.fonts.push(fallback);
        let old = host.fonts.clone();
        let mut generated = compile_managed_scene(&input, &hash(&input)).unwrap();
        namespace_fonts(&mut generated, "harbor").unwrap();
        merge_scoped_fonts(&mut host, &generated.fonts).unwrap();
        assert_eq!(
            host.font_scope.as_ref().unwrap(),
            &old.iter().map(|font| font.id.clone()).collect::<Vec<_>>()
        );
        assert_eq!(&host.fonts[..old.len()], old.as_slice());
        let count = host.fonts.len();
        merge_scoped_fonts(&mut host, &generated.fonts).unwrap();
        assert_eq!(host.fonts.len(), count);
        let mut replacement = generated.fonts[0].clone();
        replacement.family.push_str(" conflict");
        assert!(merge_scoped_fonts(&mut host, &[replacement]).is_err());
    }
    #[test]
    fn font_namespace_covers_root_masks_and_dormant_definitions() {
        let input = source("harbor");
        let mut generated = compile_managed_scene(&input, &hash(&input)).unwrap();
        let source_id = generated.fonts[0].id.clone();
        let text = Content::Text {
            text: "scope".into(),
            font: source_id.clone(),
            size: 20.0,
            max_width: 80.0,
        };
        let glyph: Content = serde_json::from_value(serde_json::json!({
            "type":"glyph_field","field":{"glyph":{"text":"B","font":source_id,"size":12,
            "max_width":32,"alpha_threshold":128,"texel_size":1,"distance_range":12},
            "blobs":[],"operation":"union","smoothness":0,"soft_edge":1}
        }))
        .unwrap();
        let mut layer = generated.layers[0].clone();
        layer.content = text.clone();
        layer.mask = Some(rve_scene::Mask {
            content: glyph,
            transform: Transform::default(),
            animations: vec![],
            invert: false,
        });
        generated.layers.push(layer.clone());
        // The definition is deliberately unreferenced; it still needs admission-safe bindings.
        generated.compositions.push(Composition {
            id: "dormant".into(),
            width: generated.width,
            height: generated.height,
            duration_frames: generated.duration_frames,
            seed: 0,
            background: [0.0; 4],
            font_scope: None,
            layers: vec![layer],
            camera: None,
            rig: None,
            pixel_canvas: None,
        });
        namespace_fonts(&mut generated, "harbor").unwrap();
        let alias = &generated.fonts[0].id;
        for layer in [
            generated.layers.last().unwrap(),
            &generated.compositions.last().unwrap().layers[0],
        ] {
            assert!(matches!(&layer.content, Content::Text { font, .. } if font == alias));
            assert!(
                matches!(&layer.mask.as_ref().unwrap().content, Content::GlyphField { field } if &field.glyph.font == alias)
            );
        }
    }
    fn empty_host(source: &RecipeSourceEnvelope) -> Scene {
        let mut host = compile_managed_scene(source, &hash(source)).unwrap();
        host.authoring = None;
        host.authoring_instances.clear();
        host.schema_version = 18;
        host.layers.clear();
        host.compositions.clear();
        host.background = [0.0; 4];
        host.seed ^= 0x7edc_3456;
        host
    }

    fn existing_scene23_textured_host(source: &RecipeSourceEnvelope) -> Scene {
        let mut host = empty_host(source);
        host.schema_version = 22;
        let mut host = attach_managed_instance(&host, source, &hash(source)).unwrap();
        // Model an already authored Scene23 host without granting a migration or
        // instance mutation permission to the new audio-only verification path.
        host.schema_version = 23;
        let native = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../../examples/native3d-textured/scene.json"
        ))
        .unwrap();
        host.assets.extend(native.assets);
        host.layers.extend(native.layers);
        host.validate().unwrap();
        host
    }

    #[test]
    fn instance_scene23_audio_edit_preserves_textured_host_and_exact_roundtrip() {
        use crate::scene_edit::{
            EditOperation, EditRequest, apply_audio_edits_with_instance_sources,
        };
        let first = source("harbor");
        let digest = hash(&first);
        let host = existing_scene23_textured_host(&first);
        let original = encoded(&host).unwrap();
        let request = EditRequest {
            version: 1,
            operations: vec![EditOperation::ReplaceAudio {
                audio: Box::new(
                    serde_json::from_value(serde_json::json!({
                        "sample_rate":48000,"channels":2,"assets":[],"tracks":[],"word_cues":[]
                    }))
                    .unwrap(),
                ),
            }],
        };
        let sources = [(first.clone(), digest.clone())];
        let edited = apply_audio_edits_with_instance_sources(&host, &request, &sources).unwrap();
        let reread_host = rve_scene::parse_scene_bytes(&original).unwrap();
        let reopened_edit =
            apply_audio_edits_with_instance_sources(&reread_host, &request, &sources).unwrap();
        assert_eq!(encoded(&edited).unwrap(), encoded(&reopened_edit).unwrap());
        persisted_stable(&edited).unwrap();
        assert!(edited.audio.is_some());
        assert_eq!(host.layers, edited.layers);
        assert_eq!(host.compositions, edited.compositions);
        assert_eq!(host.assets, edited.assets);
        assert_eq!(host.fonts, edited.fonts);
        assert_eq!(host.authoring_instances, edited.authoring_instances);
        assert!(matches!(
            edited.layers.last().unwrap().content,
            Content::Scene3dTextured { .. }
        ));
        assert_eq!(encoded(&host).unwrap(), original);
        verify_managed_instance_for_audio_edit(&edited, "harbor", &first, &digest).unwrap();
        // Scene23 verification and recomposition preserve unrelated textures; duplicate attach is rejected.
        verify_managed_instance(&host, "harbor", &first, &digest).unwrap();
        assert!(attach_managed_instance(&host, &first, &digest).is_err());
        let recomposed =
            recompose_managed_instance(&host, "harbor", &first, &digest, &first, &digest).unwrap();
        assert_eq!(recomposed.layers.last(), host.layers.last());
        assert_eq!(recomposed.assets, host.assets);
        assert!(migrate_managed_instances_to_scene22(&host, &sources).is_err());
        assert!(crate::scene_edit::apply_edit_operations(&host, &request).is_err());
    }

    #[test]
    fn source_aware_scene23_instance_migration_and_textured_recompose() {
        let first = source("harbor");
        let digest = hash(&first);
        let sources = [(first.clone(), digest.clone())];
        for version in 18..=22 {
            let mut base = empty_host(&first);
            base.schema_version = version;
            let attached = attach_managed_instance(&base, &first, &digest).unwrap();
            let before = encoded(&attached).unwrap();
            let migrated = migrate_managed_instances_to_scene23(&attached, &sources).unwrap();
            assert_eq!(migrated.schema_version, 23);
            verify_managed_instance(&migrated, "harbor", &first, &digest).unwrap();
            persisted_stable(&migrated).unwrap();
            assert_eq!(encoded(&attached).unwrap(), before);
            assert!(
                migrate_managed_instances_to_scene23(&attached, &[(first.clone(), "0".repeat(64))])
                    .is_err()
            );
        }
        let host = existing_scene23_textured_host(&first);
        let mut replacement = first.clone();
        replacement
            .recipe
            .request
            .content
            .text
            .insert("title".into(), "Scene23 revised".into());
        let new_hash = hash(&replacement);
        let changed =
            recompose_managed_instance(&host, "harbor", &first, &digest, &replacement, &new_hash)
                .unwrap();
        assert_eq!(changed.schema_version, 23);
        assert_eq!(changed.layers.last(), host.layers.last());
        assert_eq!(changed.assets, host.assets);
        verify_managed_instance(&changed, "harbor", &replacement, &new_hash).unwrap();
        assert!(verify_managed_instance(&changed, "harbor", &first, &digest).is_err());
        assert!(
            recompose_managed_instance(
                &host,
                "harbor",
                &first,
                &"0".repeat(64),
                &replacement,
                &new_hash
            )
            .is_err()
        );
    }

    #[test]
    fn scene23_attach_and_theme_preserve_other_instances_and_textured_host() {
        let first = source("harbor");
        let second = source("island");
        let first_hash = hash(&first);
        let second_hash = hash(&second);
        let mut host = existing_scene23_textured_host(&first);
        // Preserve root audio and the unrelated textured layer through both edits.
        let audio_scene: Scene = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../../examples/audio-driver-sync/scene.json"
        ))
        .unwrap();
        host.audio = audio_scene.audio;
        let before = encoded(&host).unwrap();
        let textured = host.layers.last().unwrap().clone();
        let attached = attach_managed_instance(&host, &second, &second_hash).unwrap();
        assert_eq!(encoded(&host).unwrap(), before);
        assert_eq!(attached.layers[host.layers.len() - 1], textured);
        assert_eq!(attached.assets, host.assets);
        assert_eq!(attached.audio, host.audio);
        verify_managed_instance(&attached, "harbor", &first, &first_hash).unwrap();
        verify_managed_instance(&attached, "island", &second, &second_hash).unwrap();
        assert!(attach_managed_instance(&host, &second, &"0".repeat(64)).is_err());
        let other = attached.authoring_instances[1].clone();
        let updates = BTreeMap::from([("accent".to_string(), [0.05, 0.2, 0.9, 1.0])]);
        let themed =
            prepare_instance_theme(&attached, "harbor", &first, &first_hash, &updates).unwrap();
        assert_eq!(themed.scene.layers[host.layers.len() - 1], textured);
        assert_eq!(themed.scene.assets, host.assets);
        assert_eq!(themed.scene.audio, host.audio);
        assert_eq!(themed.scene.authoring_instances[1], other);
        verify_managed_instance(&themed.scene, "island", &second, &second_hash).unwrap();
        verify_managed_instance(
            &themed.scene,
            "harbor",
            &themed.source,
            &themed.storage_hash,
        )
        .unwrap();
        assert!(
            prepare_instance_theme(&attached, "harbor", &first, &"0".repeat(64), &updates).is_err()
        );
        persisted_stable(&themed.scene).unwrap();
    }

    #[test]
    fn scene23_instance_migration_rejects_omitted_duplicate_and_tampered_sources() {
        let first = source("harbor");
        let second = source("island");
        let first_hash = hash(&first);
        let second_hash = hash(&second);
        let mut host = empty_host(&first);
        host.schema_version = 22;
        let host = attach_managed_instance(&host, &first, &first_hash).unwrap();
        let host = attach_managed_instance(&host, &second, &second_hash).unwrap();
        let original = encoded(&host).unwrap();
        let mut altered_source = first.clone();
        altered_source
            .recipe
            .request
            .content
            .text
            .insert("title".into(), "Forged".into());
        for sources in [
            vec![(first.clone(), first_hash.clone())],
            vec![
                (first.clone(), first_hash.clone()),
                (first.clone(), first_hash.clone()),
            ],
            vec![
                (altered_source, first_hash.clone()),
                (second.clone(), second_hash.clone()),
            ],
        ] {
            assert!(migrate_managed_instances_to_scene23(&host, &sources).is_err());
            assert_eq!(encoded(&host).unwrap(), original);
        }
        let mut changed = host.clone();
        let owner = changed.authoring_instances[0].owner_layer_id.clone();
        changed
            .layers
            .iter_mut()
            .find(|layer| layer.id == owner)
            .unwrap()
            .transform
            .x += 1.0;
        assert!(
            migrate_managed_instances_to_scene23(
                &changed,
                &[(first, first_hash), (second, second_hash)]
            )
            .is_err()
        );
        assert_eq!(encoded(&host).unwrap(), original);
    }

    #[test]
    fn instance_scene23_audio_edit_rejects_owned_tampering_and_source_mismatch() {
        use crate::scene_edit::{
            EditOperation, EditRequest, apply_audio_edits_with_instance_sources,
        };
        let first = source("harbor");
        let digest = hash(&first);
        let host = existing_scene23_textured_host(&first);
        let request = EditRequest {
            version: 1,
            operations: vec![EditOperation::ReplaceAudio {
                audio: Box::new(
                    serde_json::from_value(serde_json::json!({
                        "sample_rate":48000,"channels":2,"assets":[],"tracks":[],"word_cues":[]
                    }))
                    .unwrap(),
                ),
            }],
        };
        let sources = [(first.clone(), digest.clone())];
        let mut changed = host.clone();
        let owner = changed.authoring_instances[0].owner_layer_id.clone();
        changed
            .layers
            .iter_mut()
            .find(|layer| layer.id == owner)
            .unwrap()
            .color[0] = 0.25;
        assert!(apply_audio_edits_with_instance_sources(&changed, &request, &sources).is_err());
        let mut changed = host.clone();
        changed.authoring_instances[0].subtree_digest = "0".repeat(64);
        assert!(apply_audio_edits_with_instance_sources(&changed, &request, &sources).is_err());
        assert!(apply_audio_edits_with_instance_sources(&host, &request, &[]).is_err());
        assert!(
            apply_audio_edits_with_instance_sources(
                &host,
                &request,
                &[(first.clone(), "0".repeat(64))]
            )
            .is_err()
        );
        let different = source("island");
        let different_hash = hash(&different);
        assert!(
            apply_audio_edits_with_instance_sources(
                &host,
                &request,
                &[(different, different_hash)]
            )
            .is_err()
        );
        assert!(host.audio.is_none());
    }

    #[test]
    fn instance_scene23_audio_edit_preserves_recipe_required_audio() {
        use crate::scene_edit::{
            EditOperation, EditRequest, apply_audio_edits_with_instance_sources,
        };
        let mut first = source("harbor");
        first.recipe.request.audio = Some(
            serde_json::from_value(serde_json::json!({
                "sample_rate":48000,"channels":2,"assets":[],"tracks":[],"word_cues":[]
            }))
            .unwrap(),
        );
        let digest = hash(&first);
        let host = existing_scene23_textured_host(&first);
        let before = encoded(&host).unwrap();
        let request = EditRequest {
            version: 1,
            operations: vec![EditOperation::RemoveAudio {}],
        };
        assert!(
            apply_audio_edits_with_instance_sources(&host, &request, &[(first, digest)]).is_err()
        );
        assert_eq!(encoded(&host).unwrap(), before);
    }

    #[test]
    fn instance_audio_preflight_rejects_requests_and_host_before_source_hashing() {
        use crate::scene_edit::{
            EditOperation, EditRequest, MAX_EDIT_OPERATIONS, MAX_EDIT_REQUEST_BYTES,
            apply_audio_edits_with_instance_sources, preflight_edit_request,
        };
        let first = source("harbor");
        let digest = hash(&first);
        let host = attach_managed_instance(&empty_host(&first), &first, &digest).unwrap();
        // A bad source hash would otherwise mask errors from unbounded caller inputs.
        let sources = [(first, "0".repeat(64))];
        let requests = [
            EditRequest {
                version: 2,
                operations: vec![EditOperation::RemoveAudio {}],
            },
            EditRequest {
                version: 1,
                operations: vec![EditOperation::RemoveAudio {}; MAX_EDIT_OPERATIONS + 1],
            },
            EditRequest {
                version: 1,
                operations: vec![EditOperation::AddAudioAsset {
                    asset: rve_scene::AudioAsset {
                        id: "x".repeat(MAX_EDIT_REQUEST_BYTES),
                        path: "a.wav".into(),
                    },
                }],
            },
        ];
        for request in &requests {
            let expected = preflight_edit_request(&host, request)
                .unwrap_err()
                .to_string();
            let actual = apply_audio_edits_with_instance_sources(&host, request, &sources)
                .unwrap_err()
                .to_string();
            assert_eq!(actual, expected);
        }
        let request = EditRequest {
            version: 1,
            operations: vec![EditOperation::RemoveAudio {}],
        };
        let mut invalid_host = host;
        invalid_host.width = 0;
        let expected = preflight_edit_request(&invalid_host, &request)
            .unwrap_err()
            .to_string();
        let actual = apply_audio_edits_with_instance_sources(&invalid_host, &request, &sources)
            .unwrap_err()
            .to_string();
        assert_eq!(actual, expected);
    }

    #[test]
    fn instance_verified_audio_edit_preserves_owned_graph_and_rejects_bad_sources() {
        use crate::scene_edit::{
            EditOperation, EditRequest, apply_audio_edits_with_instance_sources,
        };
        let first = source("harbor");
        let digest = hash(&first);
        let host = attach_managed_instance(&empty_host(&first), &first, &digest).unwrap();
        assert!(host.audio.is_none());
        let audio = serde_json::from_value(serde_json::json!({
            "sample_rate":48000,"channels":2,"assets":[],"tracks":[],"word_cues":[]
        }))
        .unwrap();
        let request = EditRequest {
            version: 1,
            operations: vec![EditOperation::ReplaceAudio {
                audio: Box::new(audio),
            }],
        };
        let sources = vec![(first.clone(), digest.clone())];
        let edited = apply_audio_edits_with_instance_sources(&host, &request, &sources).unwrap();
        assert!(edited.audio.is_some());
        assert!(host.audio.is_none());
        assert_eq!(host.authoring_instances, edited.authoring_instances);
        verify_managed_instance(&edited, "harbor", &first, &digest).unwrap();
        assert!(apply_audio_edits_with_instance_sources(&host, &request, &[]).is_err());
        assert!(
            apply_audio_edits_with_instance_sources(
                &host,
                &request,
                &[(first.clone(), "0".repeat(64))]
            )
            .is_err()
        );
        let mut changed_source = first.clone();
        changed_source.recipe.request.instance_id = "different".into();
        assert!(
            apply_audio_edits_with_instance_sources(
                &host,
                &request,
                &[(changed_source, digest.clone())]
            )
            .is_err()
        );
        let second = source("island");
        let second_digest = hash(&second);
        let two = attach_managed_instance(&host, &second, &second_digest).unwrap();
        // Equal source counts cannot hide duplicate identities or omit a receipt.
        assert!(
            apply_audio_edits_with_instance_sources(
                &two,
                &request,
                &[
                    (first.clone(), digest.clone()),
                    (first.clone(), digest.clone())
                ]
            )
            .is_err()
        );
        let non_audio = EditRequest {
            version: 1,
            operations: vec![EditOperation::SetDuration {
                duration_frames: host.duration_frames,
            }],
        };
        assert!(apply_audio_edits_with_instance_sources(&host, &non_audio, &sources).is_err());
        assert!(crate::scene_edit::apply_edit_operations(&host, &request).is_err());
    }

    #[test]
    fn instance_required_audio_cannot_be_removed_by_verified_edit() {
        use crate::scene_edit::{
            EditOperation, EditRequest, apply_audio_edits_with_instance_sources,
        };
        let mut first = source("harbor");
        // The source itself owns this audio requirement, so a host edit must retain it.
        first.recipe.request.audio = Some(
            serde_json::from_value(serde_json::json!({
                "sample_rate":48000,"channels":2,"assets":[],"tracks":[],"word_cues":[]
            }))
            .unwrap(),
        );
        let digest = hash(&first);
        let host = attach_managed_instance(&empty_host(&first), &first, &digest).unwrap();
        let request = EditRequest {
            version: 1,
            operations: vec![EditOperation::RemoveAudio {}],
        };
        assert!(
            apply_audio_edits_with_instance_sources(&host, &request, &[(first, digest)]).is_err()
        );
        assert!(host.audio.is_some());
    }

    #[test]
    fn scene21_instance_migration_checks_each_source_and_preserves_ownership() {
        let first = source("harbor");
        let digest = hash(&first);
        let host = attach_managed_instance(&empty_host(&first), &first, &digest).unwrap();
        let migrated =
            migrate_managed_instances_to_scene21(&host, &[(first.clone(), digest.clone())])
                .unwrap();
        assert_eq!(migrated.schema_version, 21);
        assert_eq!(migrated.authoring_instances.len(), 1);
        verify_managed_instance(&migrated, "harbor", &first, &digest).unwrap();
        assert!(migrate_managed_instances_to_scene21(&host, &[(first, "0".repeat(64))]).is_err());
    }

    #[test]
    fn source_aware_migration_preserves_receipts_pixels_and_external_references() {
        use rve_render::{Backend, RenderError, Renderer};
        let mut first = source("harbor");
        first.recipe.request.fonts.push(rve_scene::FontAsset {
            id: "hebrew".into(),
            path: "assets/fonts/NotoSansHebrew-Regular.ttf".into(),
            family: "Noto Sans Hebrew".into(),
        });
        first.recipe.request.fonts.push(rve_scene::FontAsset {
            id: "arabic".into(),
            path: "assets/fonts/NotoNaskhArabic-Regular.ttf".into(),
            family: "Noto Naskh Arabic".into(),
        });
        first
            .recipe
            .request
            .content
            .text
            .insert("title".into(), "שלום HELLO".into());
        let mut second = first.clone();
        second.recipe.request.instance_id = "island".into();
        second
            .recipe
            .request
            .content
            .text
            .insert("title".into(), "العربية".into());
        let first_hash = hash(&first);
        let second_hash = hash(&second);
        let mut host = attach_managed_instance(&empty_host(&first), &first, &first_hash).unwrap();
        host = attach_managed_instance(&host, &second, &second_hash).unwrap();
        // An unrelated visible layer references an owned composition by its stable ID.
        let reference = host.authoring_instances[0].root_composition_id.clone();
        host.layers
            .insert(0, default_owner("manual.reference".into(), reference));
        let old_layer_order: Vec<_> = host.layers.iter().map(|layer| layer.id.clone()).collect();
        let old_comp_order: Vec<_> = host
            .compositions
            .iter()
            .map(|item| item.id.clone())
            .collect();
        let before_bytes = encoded(&host).unwrap();
        let migrated = migrate_managed_instances_to_scene19(
            &host,
            &[
                (second.clone(), second_hash.clone()),
                (first.clone(), first_hash.clone()),
            ],
        )
        .unwrap();
        assert_eq!(encoded(&host).unwrap(), before_bytes);
        assert_eq!(migrated.schema_version, 19);
        assert_eq!(
            migrated
                .layers
                .iter()
                .map(|layer| layer.id.clone())
                .collect::<Vec<_>>(),
            old_layer_order
        );
        assert_eq!(
            migrated
                .compositions
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>(),
            old_comp_order
        );
        verify_managed_instance(&migrated, "harbor", &first, &first_hash).unwrap();
        verify_managed_instance(&migrated, "island", &second, &second_hash).unwrap();
        let reopened: Scene = serde_json::from_slice(&encoded(&migrated).unwrap()).unwrap();
        verify_managed_instance(&reopened, "harbor", &first, &first_hash).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for backend in [Backend::Cpu, Backend::Gpu] {
            let mut old = match Renderer::new_with_backend(&host, &root, backend) {
                Ok(renderer) => renderer,
                Err(RenderError::GpuFeatureDisabled)
                    if std::env::var_os("RVE_REQUIRE_SUBTREE_GPU").is_none() =>
                {
                    continue;
                }
                Err(error) => panic!("GPU verification failed: {error}"),
            };
            let mut new = Renderer::new_with_backend(&reopened, &root, backend).unwrap();
            for frame in [0, 145] {
                assert_eq!(
                    old.render(&host, frame).unwrap().rgba,
                    new.render(&reopened, frame).unwrap().rgba
                );
            }
        }
    }

    #[test]
    fn source_aware_migration_rejects_missing_or_tampered_ownership() {
        let first = source("harbor");
        let first_hash = hash(&first);
        let host = attach_managed_instance(&empty_host(&first), &first, &first_hash).unwrap();
        let bytes = encoded(&host).unwrap();
        assert!(migrate_managed_instances_to_scene19(&host, &[]).is_err());
        assert!(
            migrate_managed_instances_to_scene19(&host, &[(first.clone(), "wrong".into())])
                .is_err()
        );
        let mut modified = host.clone();
        modified.layers[0].color[0] = 0.25;
        assert!(migrate_managed_instances_to_scene19(&modified, &[(first, first_hash)]).is_err());
        assert_eq!(encoded(&host).unwrap(), bytes);
    }

    #[test]
    fn source_aware_migration_rejects_alias_collision_and_font_limit() {
        let mut first = source("harbor");
        let mut generated = compile_managed_scene(&first, &hash(&first)).unwrap();
        namespace_fonts(&mut generated, "harbor").unwrap();
        let mut collision = first.recipe.request.fonts[0].clone();
        collision.id = generated.fonts[0].id.clone();
        collision.family.push_str(" conflict");
        first.recipe.request.fonts.push(collision);
        let digest = hash(&first);
        let host = attach_managed_instance(&empty_host(&first), &first, &digest).unwrap();
        let bytes = encoded(&host).unwrap();
        // A host declaration can deliberately occupy a derived ID with another descriptor.
        assert!(migrate_managed_instances_to_scene19(&host, &[(first, digest)]).is_err());
        assert_eq!(encoded(&host).unwrap(), bytes);

        let mut first = source("harbor");
        let face = first.recipe.request.fonts[0].clone();
        for index in 1..33 {
            let mut additional = face.clone();
            additional.id = format!("font-{index}");
            first.recipe.request.fonts.push(additional);
        }
        let mut second = first.clone();
        second.recipe.request.instance_id = "island".into();
        let first_hash = hash(&first);
        let second_hash = hash(&second);
        let host = attach_managed_instance(&empty_host(&first), &first, &first_hash).unwrap();
        let host = attach_managed_instance(&host, &second, &second_hash).unwrap();
        let bytes = encoded(&host).unwrap();
        // Keeping root fallback plus per-instance aliases would exceed 64 declarations.
        assert!(
            migrate_managed_instances_to_scene19(
                &host,
                &[(first, first_hash), (second, second_hash)]
            )
            .is_err()
        );
        assert_eq!(encoded(&host).unwrap(), bytes);
    }

    #[test]
    fn scene19_scoped_instances_preserve_fallback_pixels_and_lifecycle() {
        use rve_render::{Backend, Renderer};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut first = source("harbor");
        first
            .recipe
            .request
            .content
            .text
            .insert("title".into(), "שלום HELLO".into());
        first.recipe.request.fonts.push(rve_scene::FontAsset {
            id: "fallback".into(),
            path: "assets/fonts/NotoSansHebrew-Regular.ttf".into(),
            family: "Noto Sans Hebrew".into(),
        });
        let first_hash = hash(&first);
        let standalone = compile_managed_scene(&first, &first_hash).unwrap();
        let mut empty = empty_host(&first);
        empty.schema_version = 19;
        // The host has no Hebrew face, while the incoming instance does.
        empty.fonts.truncate(1);
        let attached = attach_managed_instance(&empty, &first, &first_hash).unwrap();
        let mut source_renderer =
            Renderer::new_with_backend(&standalone, &root, Backend::Cpu).unwrap();
        let mut wrapped_renderer =
            Renderer::new_with_backend(&attached, &root, Backend::Cpu).unwrap();
        for frame in [0, 145] {
            assert_eq!(
                source_renderer.render(&standalone, frame).unwrap().rgba,
                wrapped_renderer.render(&attached, frame).unwrap().rgba
            );
        }
        // Give the host visible fallback-sensitive text and hide imported content at frame zero.
        let mut host = empty.clone();
        let mut host_fallback = first.recipe.request.fonts[1].clone();
        host_fallback.id = "host-hebrew".into();
        host.fonts.push(host_fallback);
        let mut host_text = standalone.layers[0].clone();
        host_text.id = "host.text".into();
        host.layers.push(host_text);
        let with_first = attach_managed_instance(&host, &first, &first_hash).unwrap();
        assert_eq!(
            with_first.font_scope.as_ref().unwrap(),
            &["sans", "host-hebrew"]
        );
        let mut hidden = with_first.clone();
        hidden.layers.last_mut().unwrap().start_frame = 1;
        let mut before = Renderer::new_with_backend(&host, &root, Backend::Cpu).unwrap();
        let mut after = Renderer::new_with_backend(&hidden, &root, Backend::Cpu).unwrap();
        let original = before.render(&host, 0).unwrap().rgba;
        assert_eq!(original, after.render(&hidden, 0).unwrap().rgba);
        // Removing the host fallback must not let the attached instance admit its Hebrew text.
        let mut missing = hidden.clone();
        missing.font_scope = Some(vec!["sans".into()]);
        let mut isolated = Renderer::new_with_backend(&missing, &root, Backend::Cpu).unwrap();
        assert!(isolated.render(&missing, 0).is_err());
        // The deliberately unioned negative control wrongly admits that missing host glyph.
        let mut unioned = missing;
        unioned.font_scope = None;
        let mut unsafe_renderer =
            Renderer::new_with_backend(&unioned, &root, Backend::Cpu).unwrap();
        assert_eq!(original, unsafe_renderer.render(&unioned, 0).unwrap().rgba);

        let mut second = source("island");
        second
            .recipe
            .request
            .content
            .text
            .insert("title".into(), "العربية".into());
        second.recipe.request.fonts.push(rve_scene::FontAsset {
            id: "fallback".into(),
            path: "assets/fonts/NotoNaskhArabic-Regular.ttf".into(),
            family: "Noto Naskh Arabic".into(),
        });
        let second_hash = hash(&second);
        let both = attach_managed_instance(&with_first, &second, &second_hash).unwrap();
        verify_managed_instance(&both, "harbor", &first, &first_hash).unwrap();
        verify_managed_instance(&both, "island", &second, &second_hash).unwrap();
        let other = both.authoring_instances[1].clone();
        let other_defs: Vec<_> = both
            .compositions
            .iter()
            .filter(|item| other.composition_ids.contains(&item.id))
            .cloned()
            .collect();
        let mut replacement = first.clone();
        replacement.recipe.request.fonts[1] = second.recipe.request.fonts[1].clone();
        replacement
            .recipe
            .request
            .content
            .text
            .insert("title".into(), "العربية".into());
        let replacement_hash = hash(&replacement);
        let changed = recompose_managed_instance(
            &both,
            "harbor",
            &first,
            &first_hash,
            &replacement,
            &replacement_hash,
        )
        .unwrap();
        assert_eq!(changed.authoring_instances[1], other);
        assert_eq!(
            changed
                .compositions
                .iter()
                .filter(|item| other.composition_ids.contains(&item.id))
                .cloned()
                .collect::<Vec<_>>(),
            other_defs
        );
        assert!(both.fonts.iter().all(|font| changed.fonts.contains(font)));
        let reopened: Scene = serde_json::from_slice(&encoded(&changed).unwrap()).unwrap();
        verify_managed_instance(&reopened, "harbor", &replacement, &replacement_hash).unwrap();
        verify_managed_instance(&reopened, "island", &second, &second_hash).unwrap();
        let detached = detach_managed_instance(&reopened, "harbor").unwrap();
        assert_eq!(detached.layers, reopened.layers);
        assert_eq!(detached.compositions, reopened.compositions);
        assert_eq!(detached.fonts, reopened.fonts);
        verify_managed_instance(&detached, "island", &second, &second_hash).unwrap();
    }

    #[test]
    fn scene19_same_family_font_bytes_are_isolated_on_cpu_and_metal() {
        use rve_render::{Backend, RenderError, Renderer, RendererInputs};
        use std::sync::Arc;
        let mut source = source("same-family");
        source
            .recipe
            .request
            .content
            .text
            .insert("title".into(), "AAAAAA".into());
        source.recipe.request.fonts[0].path = "assets/fonts/altered-test-font.ttf".into();
        let original = &include_bytes!("../../../../assets/fonts/NotoSans-Regular.ttf")[..];
        let mut alternate = original.to_vec();
        // Change the pinned A glyph advance without changing the font family metadata.
        let count = u16::from_be_bytes([alternate[4], alternate[5]]) as usize;
        let table = (0..count)
            .map(|index| 12 + 16 * index)
            .find(|&index| &alternate[index..index + 4] == b"hmtx")
            .unwrap();
        let offset =
            u32::from_be_bytes(alternate[table + 8..table + 12].try_into().unwrap()) as usize;
        alternate[offset + 36 * 4..offset + 36 * 4 + 2].copy_from_slice(&1200_u16.to_be_bytes());
        let inputs = |scene: &Scene| {
            let mut inputs = RendererInputs::default();
            for font in &scene.fonts {
                let data: Arc<[u8]> = if font.path.ends_with("altered-test-font.ttf") {
                    Arc::from(alternate.as_slice())
                } else {
                    Arc::from(original)
                };
                inputs.font_bytes.insert(font.id.clone(), data);
            }
            inputs
        };
        let source_hash = hash(&source);
        let standalone = compile_managed_scene(&source, &source_hash).unwrap();
        let mut host = empty_host(&source);
        host.schema_version = 19;
        host.fonts[0].path = "assets/fonts/NotoSans-Regular.ttf".into();
        let wrapped = attach_managed_instance(&host, &source, &source_hash).unwrap();
        // Compare a visible host string before and after adding the differently encoded face.
        let mut host_layer = standalone.layers[0].clone();
        host_layer.id = "host.same-family".into();
        host.layers.push(host_layer);
        let mut hidden = attach_managed_instance(&host, &source, &source_hash).unwrap();
        hidden.layers.last_mut().unwrap().start_frame = 1;
        let alias = hidden.authoring_instances[0].root_composition_id.clone();
        let imported = hidden
            .compositions
            .iter()
            .find(|item| item.id == alias)
            .unwrap()
            .font_scope
            .as_ref()
            .unwrap()[0]
            .clone();
        let mut reversed_union = hidden.clone();
        reversed_union.font_scope = Some(vec![imported, "sans".into()]);
        let mut before = Renderer::new_with_inputs(&host, inputs(&host), Backend::Cpu).unwrap();
        let mut after = Renderer::new_with_inputs(&hidden, inputs(&hidden), Backend::Cpu).unwrap();
        let expected = before.render(&host, 0).unwrap().rgba;
        assert_eq!(expected, after.render(&hidden, 0).unwrap().rgba);
        let mut unioned =
            Renderer::new_with_inputs(&reversed_union, inputs(&reversed_union), Backend::Cpu)
                .unwrap();
        assert_ne!(expected, unioned.render(&reversed_union, 0).unwrap().rgba);

        for backend in [Backend::Cpu, Backend::Gpu] {
            let mut direct =
                match Renderer::new_with_inputs(&standalone, inputs(&standalone), backend) {
                    Ok(renderer) => renderer,
                    Err(RenderError::GpuFeatureDisabled)
                        if std::env::var_os("RVE_REQUIRE_SUBTREE_GPU").is_none() =>
                    {
                        continue;
                    }
                    Err(error) => panic!("actual GPU required: {error}"),
                };
            if backend == Backend::Gpu {
                let adapter = direct
                    .gpu_adapter_info()
                    .expect("GPU adapter must be reported");
                #[cfg(target_os = "macos")]
                assert!(
                    adapter.contains("Metal"),
                    "expected actual Metal: {adapter}"
                );
            }
            let mut isolated =
                Renderer::new_with_inputs(&wrapped, inputs(&wrapped), backend).unwrap();
            for frame in [0, 145, 0] {
                // The two paths use the same backend; every raw output byte must match.
                assert_eq!(
                    direct.render(&standalone, frame).unwrap().rgba,
                    isolated.render(&wrapped, frame).unwrap().rgba
                );
            }
        }
    }

    #[test]
    fn theme_token_discovery_includes_nested_foreach_and_chart_colors() {
        fn mark(nodes: &mut [RecipeNode], chart: &mut bool, each: &mut bool, inside_each: bool) {
            for node in nodes {
                match node {
                    RecipeNode::Layer { layer } if inside_each && !*each => {
                        layer.color = ColorExpr::Token {
                            name: "each_only".into(),
                        };
                        *each = true;
                    }
                    RecipeNode::BarChart { color, .. } if !*chart => {
                        *color = ColorExpr::Token {
                            name: "chart_only".into(),
                        };
                        *chart = true;
                    }
                    RecipeNode::Group { nodes, .. } => mark(nodes, chart, each, inside_each),
                    RecipeNode::ForEach { nodes, .. } => mark(nodes, chart, each, true),
                    _ => {}
                }
            }
        }
        let mut source = source("harbor");
        source.recipe.definition = serde_json::from_str(include_str!(
            "../../../../presets/recipes/signal-workshop-v1.json"
        ))
        .unwrap();
        let (mut chart, mut each) = (false, false);
        mark(
            &mut source.recipe.definition.nodes,
            &mut chart,
            &mut each,
            false,
        );
        assert!(chart && each);
        let tokens = referenced_theme_tokens(&source);
        assert!(tokens.contains("background"));
        assert!(tokens.contains("chart_only"));
        assert!(tokens.contains("each_only"));
        assert!(!tokens.contains("not_referenced"));
    }

    #[test]
    fn instance_theme_preserves_source_inputs_other_instances_and_unowned_content() {
        let mut first = source("harbor");
        first
            .recipe
            .request
            .timeline
            .events
            .insert("start".into(), 10);
        first
            .recipe
            .request
            .timeline
            .events
            .insert("end".into(), 80);
        first.recipe.timing = Some(serde_json::from_str(
            r#"{"timing_version":1,"bindings":[{"role_path":["buoy","held-wake"],"start":{"type":"event","name":"start"},"end":{"type":"event","name":"end"}}]}"#,
        ).unwrap());
        first.recipe.boil = Some(
            serde_json::from_str(include_str!(
                "../../../../examples/held-ink-recipes/harbor.boil.json"
            ))
            .unwrap(),
        );
        let second = source("island");
        let initial = attach_managed_instance(&empty_host(&first), &first, &hash(&first)).unwrap();
        let mut host = attach_managed_instance(&initial, &second, &hash(&second)).unwrap();
        let mut unrelated = host.layers[0].clone();
        unrelated.id = "manual.owner".into();
        unrelated.content = Content::Circle { radius: 9.0 };
        unrelated.start_frame = 7;
        host.layers.insert(0, unrelated);
        let audio_scene: Scene = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../../examples/audio-driver-sync/scene.json"
        ))
        .unwrap();
        host.audio = audio_scene.audio;
        let old_audio = encoded(&host.audio).unwrap();
        let old_unowned = encoded(&host.layers[0]).unwrap();
        let other_record = encoded(&host.authoring_instances[1]).unwrap();
        let other_ids = host.authoring_instances[1].composition_ids.clone();
        let other_defs: Vec<_> = host
            .compositions
            .iter()
            .filter(|c| other_ids.contains(&c.id))
            .cloned()
            .collect();
        let updates = BTreeMap::from([("accent".to_string(), [0.05, 0.2, 0.9, 1.0])]);
        let result =
            prepare_instance_theme(&host, "harbor", &first, &hash(&first), &updates).unwrap();
        let mut expected_source = first.clone();
        expected_source
            .recipe
            .request
            .theme
            .insert("accent".into(), updates["accent"]);
        assert_eq!(
            encoded(&result.source).unwrap(),
            encoded(&expected_source).unwrap()
        );
        assert_ne!(result.storage_hash, hash(&first));
        assert_eq!(encoded(&result.scene.audio).unwrap(), old_audio);
        assert_eq!(encoded(&result.scene.layers[0]).unwrap(), old_unowned);
        assert_eq!(
            encoded(&result.scene.authoring_instances[1]).unwrap(),
            other_record
        );
        let other_after: Vec<_> = result
            .scene
            .compositions
            .iter()
            .filter(|c| other_ids.contains(&c.id))
            .cloned()
            .collect();
        assert_eq!(
            encoded(&other_defs).unwrap(),
            encoded(&other_after).unwrap()
        );
        let before_receipt = &host.authoring_instances[0];
        let after_receipt = &result.scene.authoring_instances[0];
        assert_eq!(before_receipt.owner_layer_id, after_receipt.owner_layer_id);
        assert_eq!(
            before_receipt.composition_ids,
            after_receipt.composition_ids
        );
        assert_eq!(before_receipt.bindings, after_receipt.bindings);
        verify_managed_instance(
            &result.scene,
            "harbor",
            &result.source,
            &result.storage_hash,
        )
        .unwrap();
        verify_managed_instance(&result.scene, "island", &second, &hash(&second)).unwrap();
        let saved: Scene = serde_json::from_slice(&encoded(&result.scene).unwrap()).unwrap();
        verify_managed_instance(&saved, "harbor", &result.source, &result.storage_hash).unwrap();
    }

    #[test]
    fn instance_theme_changes_actual_pixels_and_exact_noop_preserves_the_scene() {
        use rve_render::{Backend, Renderer};
        let source = source("harbor");
        let host = attach_managed_instance(&empty_host(&source), &source, &hash(&source)).unwrap();
        let noop = BTreeMap::from([(
            "background".into(),
            source.recipe.request.theme["background"],
        )]);
        let unchanged =
            prepare_instance_theme(&host, "harbor", &source, &hash(&source), &noop).unwrap();
        assert_eq!(encoded(&unchanged.scene).unwrap(), encoded(&host).unwrap());
        assert_eq!(unchanged.storage_hash, hash(&source));
        let update = BTreeMap::from([("background".into(), [0.8, 0.1, 0.15, 1.0])]);
        let result =
            prepare_instance_theme(&host, "harbor", &source, &hash(&source), &update).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/held-ink-recipes");
        let mut a = Renderer::new_with_backend(&host, &root, Backend::Cpu).unwrap();
        let mut b = Renderer::new_with_backend(&result.scene, &root, Backend::Cpu).unwrap();
        assert_ne!(
            a.render(&host, 145).unwrap().rgba,
            b.render(&result.scene, 145).unwrap().rgba
        );
    }

    #[test]
    fn instance_theme_rejects_unknown_unused_invalid_and_stale_inputs_without_mutation() {
        let mut source = source("harbor");
        source
            .recipe
            .request
            .theme
            .insert("unused".into(), [0.1, 0.2, 0.3, 1.0]);
        let mut host =
            attach_managed_instance(&empty_host(&source), &source, &hash(&source)).unwrap();
        let original = encoded(&host).unwrap();
        let invalid = [
            BTreeMap::new(),
            BTreeMap::from([("missing".into(), [0.0; 4])]),
            BTreeMap::from([("unused".into(), [0.0; 4])]),
            BTreeMap::from([("accent".into(), [f32::NAN, 0.0, 0.0, 1.0])]),
            BTreeMap::from([("accent".into(), [1.01, 0.0, 0.0, 1.0])]),
        ];
        for update in invalid {
            assert!(
                prepare_instance_theme(&host, "harbor", &source, &hash(&source), &update).is_err()
            );
            assert_eq!(encoded(&host).unwrap(), original);
        }
        let update = BTreeMap::from([("accent".into(), [0.0, 0.1, 0.2, 1.0])]);
        assert!(prepare_instance_theme(&host, "other", &source, &hash(&source), &update).is_err());
        assert!(
            prepare_instance_theme(&host, "harbor", &source, &"0".repeat(64), &update).is_err()
        );
        host.compositions[0].layers[0].transform.x += 1.0;
        let modified = encoded(&host).unwrap();
        assert!(prepare_instance_theme(&host, "harbor", &source, &hash(&source), &update).is_err());
        assert_eq!(encoded(&host).unwrap(), modified);
    }

    #[test]
    fn two_instances_survive_unrelated_changes_and_detach_without_pixel_edits() {
        let first = source("harbor");
        let second = source("island");
        let host = empty_host(&first);
        let one = attach_managed_instance(&host, &first, &hash(&first)).unwrap();
        let mut two = attach_managed_instance(&one, &second, &hash(&second)).unwrap();
        let mut manual = two.layers[0].clone();
        manual.id = "manual.owner".into();
        manual.content = Content::Circle { radius: 9.0 };
        manual.start_frame = 7;
        two.layers.insert(0, manual.clone());
        // Unrelated host audio is not owned by either silent recipe instance.
        let audio_scene: Scene = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../../examples/audio-driver-sync/scene.json"
        ))
        .unwrap();
        two.audio = audio_scene.audio;
        let old_audio = serde_json::to_vec(&two.audio).unwrap();
        let retained = serde_json::to_vec(&two.layers[2]).unwrap();
        let mut changed = first.clone();
        changed.recipe.request.theme.get_mut("accent").unwrap()[0] = 0.125;
        let next = recompose_managed_instance(
            &two,
            "harbor",
            &first,
            &hash(&first),
            &changed,
            &hash(&changed),
        )
        .unwrap();
        assert_eq!(next.layers[0], manual);
        assert_eq!(serde_json::to_vec(&next.audio).unwrap(), old_audio);
        assert_eq!(serde_json::to_vec(&next.layers[2]).unwrap(), retained);
        verify_managed_instance(&next, "island", &second, &hash(&second)).unwrap();
        let persisted: Scene = serde_json::from_slice(&serde_json::to_vec(&next).unwrap()).unwrap();
        verify_managed_instance(&persisted, "harbor", &changed, &hash(&changed)).unwrap();
        let repeated = recompose_managed_instance(
            &persisted,
            "harbor",
            &changed,
            &hash(&changed),
            &changed,
            &hash(&changed),
        )
        .unwrap();
        assert_eq!(
            repeated.authoring_instances[0].subtree_digest,
            persisted.authoring_instances[0].subtree_digest
        );
        let mut detached = detach_managed_instance(&persisted, "harbor").unwrap();
        detached.authoring_instances = persisted.authoring_instances.clone();
        assert_eq!(
            serde_json::to_vec(&detached).unwrap(),
            serde_json::to_vec(&persisted).unwrap()
        );
    }

    #[test]
    fn unstable_unowned_f64_is_rejected_before_any_prepared_edit() {
        let input = source("harbor");
        let mut host = empty_host(&input);
        let template = compile_managed_scene(&input, &hash(&input)).unwrap();
        let mut unrelated = template.layers[0].clone();
        unrelated.id = "unowned-precision".into();
        unrelated.content = Content::Circle { radius: 3.0 };
        unrelated.transform.x = f64::from_bits(0x3f93_28e9_1c27_97b9);
        host.layers.push(unrelated);
        let original = encoded(&host).unwrap();
        let decoded: Scene = serde_json::from_slice(&original).unwrap();
        assert_ne!(original, encoded(&decoded).unwrap());
        assert!(matches!(
            attach_managed_instance(&host, &input, &hash(&input)),
            Err(ManagedInstanceError::Conflict(_))
        ));
        assert_eq!(original, encoded(&host).unwrap());
    }

    #[test]
    fn forged_receipt_hash_cannot_redirect_a_selected_instance_to_another() {
        let a = source("harbor");
        let b = source("island");
        let host = attach_managed_instance(&empty_host(&a), &a, &hash(&a)).unwrap();
        let mut host = attach_managed_instance(&host, &b, &hash(&b)).unwrap();
        // Simulate a hand-edited but structurally valid A receipt pointing to B's source.
        host.authoring_instances[0].storage_hash = hash(&b);
        let before = encoded(&host).unwrap();
        assert!(matches!(
            verify_managed_instance(&host, "harbor", &b, &hash(&b)),
            Err(ManagedInstanceError::Conflict(_))
        ));
        assert!(matches!(
            recompose_managed_instance(&host, "harbor", &b, &hash(&b), &b, &hash(&b)),
            Err(ManagedInstanceError::Conflict(_))
        ));
        assert_eq!(encoded(&host).unwrap(), before);
        // B remains independently verifiable and was not modified by the rejected operation.
        verify_managed_instance(&host, "island", &b, &hash(&b)).unwrap();
    }

    #[test]
    fn changed_owned_nodes_collisions_and_outside_references_conflict() {
        let first = source("harbor");
        let hash = hash(&first);
        let host = empty_host(&first);
        let scene = attach_managed_instance(&host, &first, &hash).unwrap();
        assert!(attach_managed_instance(&scene, &first, &hash).is_err());
        let mut manual = scene.clone();
        manual.compositions[0].layers[0].transform.x += 1.0;
        assert!(verify_managed_instance(&manual, "harbor", &first, &hash).is_err());
        assert!(
            recompose_managed_instance(&manual, "harbor", &first, &hash, &first, &hash).is_err()
        );
        let mut external = scene.clone();
        let mut layer = external.layers[0].clone();
        layer.id = "outside".into();
        external.layers.push(layer);
        assert!(
            recompose_managed_instance(&external, "harbor", &first, &hash, &first, &hash).is_err()
        );
        let mut bad_font = host;
        bad_font.fonts[0].family.push_str(" changed");
        assert!(attach_managed_instance(&bad_font, &first, &hash).is_err());
        let mut extra_font = empty_host(&first);
        let mut fallback = extra_font.fonts[0].clone();
        fallback.id = "extra-fallback".into();
        extra_font.fonts.push(fallback);
        assert!(attach_managed_instance(&extra_font, &first, &hash).is_err());
        let mut missing_font = empty_host(&first);
        missing_font.fonts.clear();
        assert!(attach_managed_instance(&missing_font, &first, &hash).is_err());
    }

    #[test]
    fn isolated_wrapper_matches_source_cpu_pixels_with_different_host_seed() {
        use rve_render::{Backend, Renderer};
        let source = source("harbor");
        let standalone = compile_managed_scene(&source, &hash(&source)).unwrap();
        let wrapped =
            attach_managed_instance(&empty_host(&source), &source, &hash(&source)).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/held-ink-recipes");
        let mut a = Renderer::new_with_backend(&standalone, &root, Backend::Cpu).unwrap();
        let mut b = Renderer::new_with_backend(&wrapped, &root, Backend::Cpu).unwrap();
        for frame in [0, 37, 145, 299] {
            assert_eq!(
                a.render(&standalone, frame).unwrap().rgba,
                b.render(&wrapped, frame).unwrap().rgba
            );
        }
    }
}
