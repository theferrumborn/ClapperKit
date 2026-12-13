//! Bounded, transactional edits for scenes without managed authoring ownership.

use crate::ProjectError;
use rve_scene::scene3d::{
    Axis3d, AxisTrack3d, Camera3d, DirectionalLight3d, Material3d, Mesh3d, Object3d, Scene3d,
};
use rve_scene::scene3d_eval::AnimatedSkinJoint3d;
use rve_scene::texture3d::TextureBindings3d;
use rve_scene::{
    Asset, AudioAsset, AudioTimeline, AudioTrack, Composition, Content, Easing, Effect, FontAsset,
    Gradient, Keyframe, Layer, Mask, Property, Rig, RigAttachment, RigPlayback, Scene,
    TimelineChain, Track, Transform,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::sync::Arc;

pub const EDIT_REQUEST_VERSION: u32 = 1;
pub const MAX_EDIT_OPERATIONS: usize = 128;
pub const MAX_EDIT_REQUEST_BYTES: usize = 1024 * 1024;

/// Parse a bounded CLI request directly with the exact decimal decoder.
pub fn parse_edit_request(bytes: &[u8]) -> Result<EditRequest, ProjectError> {
    if bytes.len() > MAX_EDIT_REQUEST_BYTES {
        return Err(invalid("edit request exceeds 1 MiB"));
    }
    rve_scene::parse_exact_typed_json(bytes, MAX_EDIT_REQUEST_BYTES as u64)
        .map_err(|error| invalid(format!("edit request JSON: {error}")))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditRequest {
    pub version: u32,
    pub operations: Vec<EditOperation>,
}

/// Final rig state for one root or composition owner in a multi-owner transaction.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigScopeUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<String>,
    // The caller must distinguish preserving an unlisted owner from clearing a listed one.
    #[serde(deserialize_with = "required_option")]
    pub rig: Option<Box<Rig>>,
    pub layers: Vec<RigLayerUpdate>,
}

/// Final binding and instance-playback state for one layer in a selected owner.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigLayerUpdate {
    pub id: String,
    // Explicit null is a removal; omission must not erase an existing binding.
    #[serde(deserialize_with = "required_option")]
    pub attachment: Option<RigAttachment>,
    #[serde(deserialize_with = "required_option")]
    pub playback: Option<RigPlayback>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditOperation {
    SetLayerTransform {
        id: String,
        transform: Transform,
    },
    SetLayerColor {
        id: String,
        color: [f32; 4],
    },
    SetScopedLayerTransform {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        transform: Transform,
    },
    SetScopedLayerColor {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        color: [f32; 4],
    },
    SetScopedLayerGradient {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        gradient: Gradient,
    },
    RemoveScopedLayerGradient {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
    },
    SetScopedLayerEffects {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        effects: Vec<Effect>,
    },
    /// Replace a caption layer's colour and effect chain with a named preset.
    ApplyCaptionStyle {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        /// `plain`, `outline`, `shadow`, `glow` or `highlight`.
        preset: String,
    },
    SetScopedLayerMask {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        mask: Box<Mask>,
    },
    RemoveScopedLayerMask {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
    },
    SetText {
        id: String,
        text: String,
    },
    SetScopedText {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        text: String,
    },
    ReplaceLayerContent {
        id: String,
        content: Box<Content>,
    },
    ReplaceScopedLayerContent {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        content: Box<Content>,
    },
    SetLayerWindow {
        id: String,
        start_frame: u64,
        // Missing is an error; explicit null means the scene's end.
        #[serde(deserialize_with = "required_optional_frame")]
        end_frame: Option<u64>,
    },
    SetScopedLayerWindow {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        start_frame: u64,
        // Require the key even when null selects the owner duration.
        #[serde(deserialize_with = "required_optional_frame")]
        end_frame: Option<u64>,
    },
    SetScopedLayerTimeline {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        timeline: TimelineChain,
    },
    RemoveScopedLayerTimeline {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
    },
    /// Replace the selected owner's complete 2D rig; the final scene validates every reference.
    SetScopedRig {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        rig: Box<Rig>,
    },
    RemoveScopedRig {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
    },
    SetScopedLayerRigAttachment {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        attachment: RigAttachment,
    },
    RemoveScopedLayerRigAttachment {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
    },
    SetScopedLayerRigPlayback {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        playback: RigPlayback,
    },
    RemoveScopedLayerRigPlayback {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
    },
    /// Publish related owner and instance rig changes as one bounded transaction.
    UpdateRigScopes {
        scopes: Vec<RigScopeUpdate>,
    },
    // Fade the upper shot in over the unchanged lower shot using owner-local frames.
    AddScopedDissolve {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        outgoing: String,
        incoming: String,
        start_frame: u64,
        end_frame: u64,
    },
    SetDuration {
        duration_frames: u64,
    },
    ReplaceAudio {
        audio: Box<AudioTimeline>,
    },
    RemoveAudio {},
    AddAudioAsset {
        asset: AudioAsset,
    },
    ReplaceAudioAsset {
        asset: AudioAsset,
    },
    RemoveAudioAsset {
        id: String,
    },
    AddAudioTrack {
        track: Box<AudioTrack>,
    },
    ReplaceAudioTrack {
        track: Box<AudioTrack>,
    },
    RemoveAudioTrack {
        id: String,
    },
    AddAsset {
        asset: Asset,
    },
    ReplaceAsset {
        asset: Asset,
    },
    RemoveAsset {
        id: String,
    },
    AddFont {
        font: FontAsset,
    },
    ReplaceFont {
        font: FontAsset,
    },
    RemoveFont {
        id: String,
    },
    AddComposition {
        composition: Box<Composition>,
    },
    // A generated graph is one edit, even when its definitions refer to each other.
    AddCompositions {
        compositions: Vec<Composition>,
    },
    ReplaceComposition {
        composition: Box<Composition>,
    },
    RemoveComposition {
        id: String,
    },
    ReplaceNativeTextureBindings {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        textures: Box<TextureBindings3d>,
    },
    SetNativeMaterialTexture {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        material: String,
        asset: String,
    },
    // Set the signed glTF tangent-normal strength of an inline textured material.
    SetNativeNormalScale {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        material: String,
        scale: f32,
    },
    SetNativeEnvironment {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        // An explicit null clears the environment. An omitted asset is a malformed edit.
        #[serde(deserialize_with = "required_option")]
        asset: Option<String>,
    },
    ReplaceNativeCamera {
        id: String,
        camera: Box<Camera3d>,
    },
    ReplaceScopedNativeCamera {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        camera: Box<Camera3d>,
    },
    AddNativeLight {
        id: String,
        light: Box<DirectionalLight3d>,
    },
    AddScopedNativeLight {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        light: Box<DirectionalLight3d>,
    },
    ReplaceNativeLight {
        id: String,
        light: Box<DirectionalLight3d>,
    },
    ReplaceScopedNativeLight {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        light: Box<DirectionalLight3d>,
    },
    RemoveNativeLight {
        id: String,
        light_id: String,
    },
    RemoveScopedNativeLight {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        light_id: String,
    },
    /// Replace or insert one world-space positional animation axis.
    SetNativeLightPositionTrack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        light_id: String,
        track: AxisTrack3d,
    },
    RemoveNativeLightPositionTrack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        light_id: String,
        axis: Axis3d,
    },
    /// Author a static thin lens in physical millimetres using an explicit scene scale.
    SetPhysicalNativeLens {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        // Switching from fixed spatial AA to aperture sampling requires an explicit edit.
        #[serde(default, skip_serializing_if = "is_false")]
        use_center_samples: bool,
        sensor_width_mm: f64,
        focal_length_mm: f64,
        f_number: f64,
        millimeters_per_unit: f64,
        focus_distance_mm: f64,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_focus_id"
        )]
        focus_object: Option<String>,
    },
    AddNativeObject {
        id: String,
        object: Box<Object3d>,
    },
    AddScopedNativeObject {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        object: Box<Object3d>,
    },
    RemoveNativeObject {
        id: String,
        object_id: String,
    },
    RemoveScopedNativeObject {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        object_id: String,
    },
    ReplaceNativeObject {
        id: String,
        object: Box<Object3d>,
    },
    ReplaceScopedNativeObject {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        object: Box<Object3d>,
    },
    AddNativeMaterial {
        id: String,
        material: Box<Material3d>,
    },
    AddScopedNativeMaterial {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        material: Box<Material3d>,
    },
    RemoveNativeMaterial {
        id: String,
        material_id: String,
    },
    RemoveScopedNativeMaterial {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        material_id: String,
    },
    ReplaceNativeMaterial {
        id: String,
        material: Box<Material3d>,
    },
    ReplaceScopedNativeMaterial {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        material: Box<Material3d>,
    },
    AddNativeMesh {
        id: String,
        mesh: Box<Mesh3d>,
    },
    AddScopedNativeMesh {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        mesh: Box<Mesh3d>,
    },
    RemoveNativeMesh {
        id: String,
        mesh_id: String,
    },
    RemoveScopedNativeMesh {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        mesh_id: String,
    },
    ReplaceNativeMesh {
        id: String,
        mesh: Box<Mesh3d>,
    },
    ReplaceScopedNativeMesh {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        mesh: Box<Mesh3d>,
    },
    ReplaceNativeSkinJoint {
        id: String,
        mesh_id: String,
        joint_index: usize,
        joint: Box<AnimatedSkinJoint3d>,
    },
    ReplaceScopedNativeSkinJoint {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        mask: bool,
        mesh_id: String,
        joint_index: usize,
        joint: Box<AnimatedSkinJoint3d>,
    },
    AddLayer {
        layer: Box<Layer>,
        index: Option<usize>,
    },
    RemoveLayer {
        id: String,
    },
    MoveLayer {
        id: String,
        index: usize,
    },
    AddScopedLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        layer: Box<Layer>,
        index: Option<usize>,
    },
    RemoveScopedLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        id: String,
    },
    MoveScopedLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        id: String,
        index: usize,
    },
    AddTrack {
        id: String,
        track: Track,
    },
    ReplaceTrack {
        id: String,
        track: Track,
    },
    RemoveTrack {
        id: String,
        property: Property,
    },
    AddScopedTrack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        track: Track,
    },
    ReplaceScopedTrack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        track: Track,
    },
    RemoveScopedTrack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        property: Property,
    },
    // Separate variants preserve existing scoped-layer track construction and JSON.
    AddScopedMaskTrack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        track: Track,
    },
    ReplaceScopedMaskTrack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        track: Track,
    },
    RemoveScopedMaskTrack {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        composition: Option<String>,
        property: Property,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

// Omission clears tracking; explicit null is not a valid authored target.
fn deserialize_focus_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

fn required_optional_frame<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<u64>::deserialize(deserializer)
}

fn required_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

fn append_compositions(scene: &mut Scene, additions: &[Composition]) -> Result<(), ProjectError> {
    if additions.is_empty() {
        return Err(invalid("composition batch must not be empty"));
    }
    let count = scene
        .compositions
        .len()
        .checked_add(additions.len())
        .ok_or_else(|| invalid("composition count overflow"))?;
    if count > rve_scene::ResourceLimits::default().max_compositions {
        return Err(invalid(
            "composition batch exceeds the scene composition limit",
        ));
    }
    let mut ids = scene
        .compositions
        .iter()
        .map(|item| item.id.as_str())
        .collect::<BTreeSet<_>>();
    for composition in additions {
        if !ids.insert(&composition.id) {
            return Err(invalid(format!(
                "composition ID {:?} already exists or is repeated in the batch",
                composition.id
            )));
        }
    }
    // Definitions may point forward within this bounded batch; validate the
    // complete candidate once instead of admitting an incomplete intermediate DAG.
    scene
        .compositions
        .try_reserve(additions.len())
        .map_err(|_| invalid("composition allocation failed"))?;
    scene.compositions.extend_from_slice(additions);
    Ok(())
}

fn invalid(message: impl Into<String>) -> ProjectError {
    ProjectError::Invalid(message.into())
}

struct RequestCounter(usize);
impl Write for RequestCounter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let next = self
            .0
            .checked_add(bytes.len())
            .ok_or_else(|| io::Error::other("edit request size overflow"))?;
        if next > MAX_EDIT_REQUEST_BYTES {
            return Err(io::Error::other("edit request exceeds 1 MiB"));
        }
        self.0 = next;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn unique_layer_index(scene: &Scene, id: &str) -> Result<usize, ProjectError> {
    let mut matching = scene
        .layers
        .iter()
        .enumerate()
        .filter(|(_, layer)| layer.id == id);
    let first = matching
        .next()
        .ok_or_else(|| invalid(format!("layer ID {id:?} was not found")))?;
    if matching.next().is_some() {
        return Err(invalid(format!("layer ID {id:?} is ambiguous")));
    }
    Ok(first.0)
}

fn unique_track_index(layer: &Layer, property: Property) -> Result<Option<usize>, ProjectError> {
    let mut matching = layer
        .animations
        .iter()
        .enumerate()
        .filter(|(_, track)| track.property == property);
    let first = matching.next().map(|(index, _)| index);
    if matching.next().is_some() {
        return Err(invalid(format!(
            "animation property {property:?} is ambiguous on layer {:?}",
            layer.id
        )));
    }
    Ok(first)
}

// Do not silently choose a target if an intermediate edit introduced duplicate IDs.
fn entry_index<'a>(
    ids: impl Iterator<Item = &'a str>,
    id: &str,
) -> Result<Option<usize>, ProjectError> {
    let mut matches = ids.enumerate().filter(|(_, candidate)| *candidate == id);
    let first = matches.next().map(|(index, _)| index);
    if matches.next().is_some() {
        return Err(invalid(format!("entry ID {id:?} is ambiguous")));
    }
    Ok(first)
}

fn existing_entry(index: Option<usize>, id: &str) -> Result<usize, ProjectError> {
    index.ok_or_else(|| invalid(format!("entry ID {id:?} was not found")))
}

fn audio_timeline_mut(scene: &mut Scene) -> Result<&mut AudioTimeline, ProjectError> {
    // Targeted edits preserve the existing root clock and authored cue indices.
    scene
        .audio
        .as_mut()
        .ok_or_else(|| invalid("scene has no audio timeline to edit"))
}

// Resolve an explicitly named owner before touching the selected local layer.
fn scoped_layer_mut<'a>(
    scene: &'a mut Scene,
    composition: Option<&str>,
    id: &str,
) -> Result<&'a mut Layer, ProjectError> {
    let layers = scoped_layers_mut(scene, composition)?;
    let index = existing_entry(
        entry_index(layers.iter().map(|layer| layer.id.as_str()), id)?,
        id,
    )?;
    Ok(&mut layers[index])
}

// Layer order belongs to the selected visual definition, not its instances.
fn scoped_layers_mut<'a>(
    scene: &'a mut Scene,
    composition: Option<&str>,
) -> Result<&'a mut Vec<Layer>, ProjectError> {
    if let Some(owner) = composition {
        let index = existing_entry(
            entry_index(scene.compositions.iter().map(|c| c.id.as_str()), owner)?,
            owner,
        )?;
        Ok(&mut scene.compositions[index].layers)
    } else {
        Ok(&mut scene.layers)
    }
}

// Rig definitions belong to one visual owner, never to an individual instance.
fn scoped_rig_mut<'a>(
    scene: &'a mut Scene,
    composition: Option<&str>,
) -> Result<&'a mut Option<Rig>, ProjectError> {
    if let Some(owner) = composition {
        let index = existing_entry(
            entry_index(scene.compositions.iter().map(|c| c.id.as_str()), owner)?,
            owner,
        )?;
        Ok(&mut scene.compositions[index].rig)
    } else {
        Ok(&mut scene.rig)
    }
}

// Grouped edits can rebind many layers without exceeding the operation-count limit.
fn update_rig_scopes(scene: &mut Scene, updates: &[RigScopeUpdate]) -> Result<(), ProjectError> {
    if updates.is_empty() {
        return Err(invalid("rig scope update must contain at least one owner"));
    }
    let mut owners = BTreeSet::new();
    for update in updates {
        let owner = update.composition.as_deref();
        if !owners.insert(owner) {
            return Err(invalid(format!("duplicate rig owner {owner:?}")));
        }
        let mut targets = BTreeSet::new();
        for layer in &update.layers {
            if !targets.insert(layer.id.as_str()) {
                return Err(invalid(format!(
                    "duplicate rig layer {:?} in owner {owner:?}",
                    layer.id
                )));
            }
        }
        *scoped_rig_mut(scene, owner)? = update.rig.as_deref().cloned();
        let layers = scoped_layers_mut(scene, owner)?;
        let mut positions = BTreeMap::new();
        for (index, layer) in layers.iter().enumerate() {
            if targets.contains(layer.id.as_str())
                && positions.insert(layer.id.as_str(), index).is_some()
            {
                return Err(invalid(format!("layer ID {:?} is ambiguous", layer.id)));
            }
        }
        let indices = update
            .layers
            .iter()
            .map(|layer| {
                positions
                    .get(layer.id.as_str())
                    .copied()
                    .ok_or_else(|| invalid(format!("entry ID {:?} was not found", layer.id)))
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Release borrowed layer IDs before applying the private candidate's mutations.
        drop(positions);
        for (layer, index) in update.layers.iter().zip(indices) {
            layers[index].rig_attachment = layer.attachment.clone();
            layers[index].rig_playback = layer.playback.clone();
        }
    }
    Ok(())
}

// An incoming source-over fade gives a linear dissolve only where both shots
// cover the same pixels opaquely; preserve the lower shot instead of fading it.
fn add_scoped_dissolve(
    scene: &mut Scene,
    composition: Option<&str>,
    outgoing: &str,
    incoming: &str,
    start: u64,
    end: u64,
) -> Result<(), ProjectError> {
    let (layers, owner_duration, camera, owner_rig) = if let Some(id) = composition {
        let index = existing_entry(
            entry_index(scene.compositions.iter().map(|item| item.id.as_str()), id)?,
            id,
        )?;
        let owner = &scene.compositions[index];
        (
            &owner.layers,
            owner.duration_frames,
            owner.camera.as_ref(),
            owner.rig.as_ref(),
        )
    } else {
        (
            &scene.layers,
            scene.duration_frames,
            scene.camera.as_ref(),
            scene.rig.as_ref(),
        )
    };
    // Dynamic depth sorting can invalidate the declared shot order at any frame.
    if camera.is_some_and(|value| value.order == rve_scene::CameraOrder::Depth) {
        return Err(invalid("dissolve requires declaration-order compositing"));
    }
    // An owner rig can change a target's opacity without a layer attachment.
    if owner_rig.is_some() {
        return Err(invalid("dissolve does not support an owner rig"));
    }
    if start >= end || end >= owner_duration {
        return Err(invalid(
            "dissolve needs increasing frames inside the owner duration",
        ));
    }
    let lower = existing_entry(
        entry_index(layers.iter().map(|v| v.id.as_str()), outgoing)?,
        outgoing,
    )?;
    let upper = existing_entry(
        entry_index(layers.iter().map(|v| v.id.as_str()), incoming)?,
        incoming,
    )?;
    // Adjacency prevents an intervening layer from changing the blend relationship.
    if lower.checked_add(1) != Some(upper) {
        return Err(invalid(
            "incoming shot must be immediately above outgoing shot",
        ));
    }
    for layer in [&layers[lower], &layers[upper]] {
        let Content::Composition { composition: child } = &layer.content else {
            return Err(invalid("dissolve targets must be composition instances"));
        };
        let index = existing_entry(
            entry_index(
                scene.compositions.iter().map(|item| item.id.as_str()),
                child,
            )?,
            child,
        )?;
        let local_end = end
            .checked_sub(layer.start_frame)
            .ok_or_else(|| invalid("shot starts after dissolve"))?;
        if layer.start_frame > start
            || layer.end_frame.unwrap_or(owner_duration) <= end
            || local_end >= scene.compositions[index].duration_frames
        {
            return Err(invalid(
                "both shot windows and child durations must cover the dissolve",
            ));
        }
        if layer.timeline.is_some()
            || layer.rig_attachment.is_some()
            || layer.audio_driver.is_some()
            || layer.transform.opacity != 1.0
            || layer
                .animations
                .iter()
                .any(|track| track.property == Property::Opacity)
        {
            return Err(invalid(
                "dissolve requires unretimed shots without opacity animation",
            ));
        }
    }
    // Tracks use the owner clock when no explicit layer timeline is present.
    let track = Track {
        property: Property::Opacity,
        keyframes: vec![
            Keyframe {
                frame: start,
                value: 0.0,
                easing: Easing::Linear,
            },
            Keyframe {
                frame: end,
                value: 1.0,
                easing: Easing::Linear,
            },
        ],
    };
    scoped_layers_mut(scene, composition)?[upper]
        .animations
        .push(track);
    Ok(())
}

// Track edits share identical duplicate/missing checks for root and scoped layers.
fn add_track(layer: &mut Layer, id: &str, track: &Track) -> Result<(), ProjectError> {
    if unique_track_index(layer, track.property)?.is_some() {
        return Err(invalid(format!(
            "animation property {:?} already exists on layer {id:?}",
            track.property
        )));
    }
    layer.animations.push(track.clone());
    Ok(())
}

fn replace_track(layer: &mut Layer, id: &str, track: &Track) -> Result<(), ProjectError> {
    let index = unique_track_index(layer, track.property)?.ok_or_else(|| {
        invalid(format!(
            "animation property {:?} was not found on layer {id:?}",
            track.property
        ))
    })?;
    layer.animations[index] = track.clone();
    Ok(())
}

fn remove_track(layer: &mut Layer, id: &str, property: Property) -> Result<(), ProjectError> {
    let index = unique_track_index(layer, property)?.ok_or_else(|| {
        invalid(format!(
            "animation property {property:?} was not found on layer {id:?}"
        ))
    })?;
    layer.animations.remove(index);
    Ok(())
}

// Masks share a layer's owner and clock but own a separate animation list.
fn mask_tracks_mut<'a>(layer: &'a mut Layer, id: &str) -> Result<&'a mut Vec<Track>, ProjectError> {
    layer
        .mask
        .as_mut()
        .map(|mask| &mut mask.animations)
        .ok_or_else(|| invalid(format!("layer {id:?} has no mask")))
}

fn mask_track_index(tracks: &[Track], property: Property) -> Result<Option<usize>, ProjectError> {
    let mut matching = tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| track.property == property);
    let first = matching.next().map(|(index, _)| index);
    if matching.next().is_some() {
        return Err(invalid(format!(
            "mask animation property {property:?} is ambiguous"
        )));
    }
    Ok(first)
}

// Conservative capacity receipt before cloning shared UV and binding vectors.
fn texture_clone_bytes(bindings: &TextureBindings3d) -> Result<u64, ProjectError> {
    let mut total = std::mem::size_of::<TextureBindings3d>() as u64
        + (2 * std::mem::size_of::<usize>() + std::mem::align_of::<TextureBindings3d>()) as u64;
    let mut charge = |bytes: usize| -> Result<(), ProjectError> {
        total = total
            .checked_add(bytes as u64)
            .ok_or_else(|| invalid("texture edit clone byte count overflow"))?;
        Ok(())
    };
    charge(
        bindings
            .mesh_uvs
            .capacity()
            .checked_mul(std::mem::size_of::<rve_scene::texture3d::MeshUvBinding3d>())
            .ok_or_else(|| invalid("texture edit clone byte count overflow"))?,
    )?;
    // Each role owns a separate allocation even when it shares the same PNG.
    for table in [
        &bindings.materials,
        &bindings.metallic_roughness,
        &bindings.emissive,
        &bindings.normal_maps,
    ] {
        charge(
            table
                .capacity()
                .checked_mul(std::mem::size_of::<
                    rve_scene::texture3d::MaterialTextureBinding3d,
                >())
                .ok_or_else(|| invalid("texture edit clone byte count overflow"))?,
        )?;
    }
    for binding in &bindings.mesh_uvs {
        charge(binding.mesh.capacity())?;
        charge(
            binding
                .uv
                .capacity()
                .checked_mul(std::mem::size_of::<[f32; 2]>())
                .ok_or_else(|| invalid("texture edit clone byte count overflow"))?,
        )?;
        // Copy-on-write edits duplicate the signed tangent stream with its UV binding.
        charge(
            binding
                .tangents
                .capacity()
                .checked_mul(std::mem::size_of::<[f32; 4]>())
                .ok_or_else(|| invalid("texture edit clone byte count overflow"))?,
        )?;
    }
    for binding in bindings.all_material_bindings() {
        charge(binding.material.capacity())?;
        charge(binding.asset.capacity())?;
    }
    Ok(total)
}

fn native_scene_mut<'a>(
    scene: &'a mut Scene,
    id: &str,
    cloned_bytes: &mut u64,
) -> Result<&'a mut Scene3d, ProjectError> {
    let index = unique_layer_index(scene, id)?;
    native_content_mut(&mut scene.layers[index].content, id, cloned_bytes)
}

// All scoped native edits use the same owner selection and COW budget.
fn scoped_native_scene_mut<'a>(
    scene: &'a mut Scene,
    composition: Option<&str>,
    id: &str,
    mask: bool,
    cloned_bytes: &mut u64,
) -> Result<&'a mut Scene3d, ProjectError> {
    let layer = scoped_layer_mut(scene, composition, id)?;
    let content = if mask {
        &mut layer
            .mask
            .as_mut()
            .ok_or_else(|| invalid(format!("layer {id:?} has no mask")))?
            .content
    } else {
        &mut layer.content
    };
    native_content_mut(content, id, cloned_bytes)
}

// Scoped and root edits share the same copy-on-write admission budget.
fn native_content_mut<'a>(
    content: &'a mut Content,
    id: &str,
    cloned_bytes: &mut u64,
) -> Result<&'a mut Scene3d, ProjectError> {
    match content {
        // Clone-on-write preserves all existing scene snapshots and other layers.
        Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => {
            // Bound cumulative copy-on-write payload before cloning shared native sources.
            if Arc::strong_count(scene) > 1 {
                let bytes = rve_scene::scene3d_memory::source_owned_bytes(scene, "edit.native")
                    .map_err(|cause| invalid(cause.to_string()))?;
                let next = cloned_bytes
                    .checked_add(bytes)
                    .ok_or_else(|| invalid("native edit clone byte count overflow"))?;
                let limits = rve_scene::ResourceLimits::default();
                if next > limits.max_scene3d_source_bytes.min(limits.max_scene_bytes) {
                    return Err(invalid("native edit copy-on-write budget exceeded"));
                }
                *cloned_bytes = next;
            }
            Ok(Arc::make_mut(scene))
        }
        _ => Err(invalid(format!("layer {id:?} is not native 3D content"))),
    }
}

// Mutate only inline lights; the enclosing transaction validates final scene limits and versions.
fn add_native_light(native: &mut Scene3d, light: &DirectionalLight3d) -> Result<(), ProjectError> {
    if entry_index(native.lights.iter().map(|item| item.id.as_str()), &light.id)?.is_some() {
        return Err(invalid(format!(
            "native light {:?} already exists",
            light.id
        )));
    }
    native
        .lights
        .try_reserve(1)
        .map_err(|_| invalid("native light allocation failed"))?;
    native.lights.push(light.clone());
    Ok(())
}

fn replace_native_light(
    native: &mut Scene3d,
    light: &DirectionalLight3d,
) -> Result<(), ProjectError> {
    let index = existing_entry(
        entry_index(native.lights.iter().map(|item| item.id.as_str()), &light.id)?,
        &light.id,
    )?;
    native.lights[index] = light.clone();
    Ok(())
}

fn remove_native_light(native: &mut Scene3d, light_id: &str) -> Result<(), ProjectError> {
    let index = existing_entry(
        entry_index(native.lights.iter().map(|item| item.id.as_str()), light_id)?,
        light_id,
    )?;
    native.lights.remove(index);
    Ok(())
}

fn light_position_tracks_mut<'a>(
    scene: &'a mut Scene,
    composition: Option<&str>,
    layer_id: &str,
    mask: bool,
    light_id: &str,
    cloned_bytes: &mut u64,
) -> Result<&'a mut Vec<AxisTrack3d>, ProjectError> {
    if scene.schema_version < 35 {
        return Err(invalid("native light position tracks require Scene35"));
    }
    let native = scoped_native_scene_mut(scene, composition, layer_id, mask, cloned_bytes)?;
    let index = existing_entry(
        entry_index(
            native.lights.iter().map(|light| light.id.as_str()),
            light_id,
        )?,
        light_id,
    )?;
    let light = &mut native.lights[index];
    // A directional source has no world position, even if another operation later removes the track.
    if light.emitter.is_none() {
        return Err(invalid("position tracks require a point or spot emitter"));
    }
    Ok(&mut light.position_tracks)
}

/// Reject invalid scenes and oversized requests before loading managed sources.
pub fn preflight_edit_request(scene: &Scene, request: &EditRequest) -> Result<(), ProjectError> {
    if request.version != EDIT_REQUEST_VERSION {
        return Err(invalid(format!(
            "unsupported edit request version {}",
            request.version
        )));
    }
    if request.operations.is_empty() || request.operations.len() > MAX_EDIT_OPERATIONS {
        return Err(invalid(format!(
            "edit request must contain 1..={MAX_EDIT_OPERATIONS} operations"
        )));
    }
    // Count canonical bytes without allocating an unbounded serialized copy.
    serde_json::to_writer(RequestCounter(0), request)
        .map_err(|error| invalid(format!("edit request size or serialization: {error}")))?;
    super::validate(scene)?;
    Ok(())
}

/// Applies every operation to a private copy and returns it only after scene validation succeeds.
pub fn apply_edit_operations(scene: &Scene, request: &EditRequest) -> Result<Scene, ProjectError> {
    preflight_edit_request(scene, request)?;
    apply_edit_operations_inner(scene, request, false)
}

/// Check that a managed-host request is valid and changes root audio only.
pub fn preflight_instance_audio_edit(
    scene: &Scene,
    request: &EditRequest,
) -> Result<(), ProjectError> {
    // Reject non-audio edits before reading any managed source files.
    preflight_edit_request(scene, request)?;
    if scene.authoring.is_some() || scene.authoring_instances.is_empty() {
        return Err(invalid(
            "audio source verification requires an instance-managed host",
        ));
    }
    if request.operations.iter().any(|operation| {
        !matches!(
            operation,
            EditOperation::ReplaceAudio { .. }
                | EditOperation::RemoveAudio { .. }
                | EditOperation::AddAudioAsset { .. }
                | EditOperation::ReplaceAudioAsset { .. }
                | EditOperation::RemoveAudioAsset { .. }
                | EditOperation::AddAudioTrack { .. }
                | EditOperation::ReplaceAudioTrack { .. }
                | EditOperation::RemoveAudioTrack { .. }
        )
    }) {
        return Err(invalid(
            "instance-managed hosts allow only verified root audio edits",
        ));
    }
    Ok(())
}

/// Edit only root audio on an instance-managed host after verifying every source.
///
/// A recipe can require an exact host audio timeline, so both the original and
/// edited scene must independently satisfy every instance's ownership contract.
pub fn apply_audio_edits_with_instance_sources(
    scene: &Scene,
    request: &EditRequest,
    sources: &[(crate::style::RecipeSourceEnvelope, String)],
) -> Result<Scene, ProjectError> {
    preflight_instance_audio_edit(scene, request)?;
    if sources.len() != scene.authoring_instances.len() {
        return Err(invalid(
            "every managed instance requires exactly one source",
        ));
    }
    let mut by_id = std::collections::BTreeMap::new();
    for (source, hash) in sources {
        struct SourceHash {
            hash: blake3::Hasher,
            remaining: usize,
        }
        impl Write for SourceHash {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if bytes.len() > self.remaining {
                    return Err(io::Error::other("recipe source exceeds byte limit"));
                }
                self.remaining -= bytes.len();
                self.hash.update(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        // Match the exact bounded envelope bytes used by the immutable source store.
        let mut writer = SourceHash {
            hash: blake3::Hasher::new(),
            remaining: crate::style::MAX_SOURCE_BYTES,
        };
        serde_json::to_writer(&mut writer, source)
            .map_err(|error| invalid(format!("recipe source hashing: {error}")))?;
        if writer.hash.finalize().to_hex().as_str() != hash {
            return Err(invalid("recipe source content does not match its hash"));
        }
        let id = source.recipe.request.instance_id.as_str();
        if by_id.insert(id, (source, hash)).is_some() {
            return Err(invalid("duplicate managed instance source"));
        }
    }
    let verify_all = |host: &Scene| -> Result<(), ProjectError> {
        for receipt in &host.authoring_instances {
            let (source, hash) = by_id
                .get(receipt.instance_id.as_str())
                .ok_or_else(|| invalid("managed instance source missing"))?;
            if *hash != &receipt.storage_hash {
                return Err(invalid("managed instance source hash differs from receipt"));
            }
            crate::style::verify_managed_instance_for_audio_edit(
                host,
                &receipt.instance_id,
                source,
                hash,
            )
            .map_err(|error| invalid(format!("managed instance verification: {error}")))?;
        }
        Ok(())
    };
    verify_all(scene)?;
    let candidate = apply_edit_operations_inner(scene, request, true)?;
    verify_all(&candidate)?;
    Ok(candidate)
}

fn apply_edit_operations_inner(
    scene: &Scene,
    request: &EditRequest,
    verified_audio: bool,
) -> Result<Scene, ProjectError> {
    if scene.authoring.is_some() || (!scene.authoring_instances.is_empty() && !verified_audio) {
        return Err(invalid(
            "managed authoring scenes cannot be edited by generic scene operations",
        ));
    }

    // Both entry points admit the host and request before cloning.
    let mut candidate = scene.clone();
    let mut native_clone_bytes = 0_u64;
    for operation in &request.operations {
        // Old scene formats cannot express these fields, even as an empty removal.
        if candidate.schema_version < 8
            && matches!(
                operation,
                EditOperation::SetScopedRig { .. }
                    | EditOperation::RemoveScopedRig { .. }
                    | EditOperation::SetScopedLayerRigAttachment { .. }
                    | EditOperation::RemoveScopedLayerRigAttachment { .. }
                    | EditOperation::SetScopedLayerRigPlayback { .. }
                    | EditOperation::RemoveScopedLayerRigPlayback { .. }
                    | EditOperation::UpdateRigScopes { .. }
            )
        {
            return Err(invalid(
                "2D rig edits require scene schema version 8 or newer",
            ));
        }
        match operation {
            EditOperation::SetLayerTransform { id, transform } => {
                let index = unique_layer_index(&candidate, id)?;
                candidate.layers[index].transform = *transform;
            }
            EditOperation::SetLayerColor { id, color } => {
                let index = unique_layer_index(&candidate, id)?;
                candidate.layers[index].color = *color;
            }
            EditOperation::SetScopedLayerTransform {
                id,
                composition,
                transform,
            } => {
                // Resolve the owner explicitly; edits to definitions affect all instances.
                scoped_layer_mut(&mut candidate, composition.as_deref(), id)?.transform =
                    *transform;
            }
            EditOperation::SetScopedLayerColor {
                id,
                composition,
                color,
            } => {
                // Existing scene validation checks final color bounds transactionally.
                scoped_layer_mut(&mut candidate, composition.as_deref(), id)?.color = *color;
            }
            EditOperation::SetScopedRig { composition, rig } => {
                *scoped_rig_mut(&mut candidate, composition.as_deref())? =
                    Some(rig.as_ref().clone());
            }
            EditOperation::RemoveScopedRig { composition } => {
                if scoped_rig_mut(&mut candidate, composition.as_deref())?
                    .take()
                    .is_none()
                {
                    return Err(invalid("selected owner has no 2D rig"));
                }
            }
            EditOperation::SetScopedLayerRigAttachment {
                id,
                composition,
                attachment,
            } => {
                scoped_layer_mut(&mut candidate, composition.as_deref(), id)?.rig_attachment =
                    Some(attachment.clone());
            }
            EditOperation::RemoveScopedLayerRigAttachment { id, composition } => {
                if scoped_layer_mut(&mut candidate, composition.as_deref(), id)?
                    .rig_attachment
                    .take()
                    .is_none()
                {
                    return Err(invalid(format!("layer {id:?} has no 2D rig attachment")));
                }
            }
            EditOperation::SetScopedLayerRigPlayback {
                id,
                composition,
                playback,
            } => {
                scoped_layer_mut(&mut candidate, composition.as_deref(), id)?.rig_playback =
                    Some(playback.clone());
            }
            EditOperation::RemoveScopedLayerRigPlayback { id, composition } => {
                if scoped_layer_mut(&mut candidate, composition.as_deref(), id)?
                    .rig_playback
                    .take()
                    .is_none()
                {
                    return Err(invalid(format!("layer {id:?} has no 2D rig playback")));
                }
            }
            EditOperation::UpdateRigScopes { scopes } => {
                // Cross-owner references are checked only after the whole edit request.
                update_rig_scopes(&mut candidate, scopes)?;
            }
            EditOperation::SetScopedLayerGradient {
                id,
                composition,
                gradient,
            } => {
                // The final validator enforces gradient geometry and the scene's version gate.
                scoped_layer_mut(&mut candidate, composition.as_deref(), id)?.gradient =
                    Some(gradient.clone());
            }
            EditOperation::RemoveScopedLayerGradient { id, composition } => {
                // An absent gradient is a caller error rather than a silent no-op.
                if scoped_layer_mut(&mut candidate, composition.as_deref(), id)?
                    .gradient
                    .take()
                    .is_none()
                {
                    return Err(invalid("selected layer has no gradient"));
                }
            }
            EditOperation::SetScopedLayerEffects {
                id,
                composition,
                effects,
            } => {
                // Preserve authored order; validate the entire candidate before publication.
                scoped_layer_mut(&mut candidate, composition.as_deref(), id)?.effects =
                    effects.clone();
            }
            EditOperation::ApplyCaptionStyle {
                id,
                composition,
                preset,
            } => {
                const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
                const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
                const DIM: [f32; 4] = [1.0, 1.0, 1.0, 0.55];
                const YELLOW: [f32; 4] = [1.0, 0.85, 0.1, 1.0];
                let outline = Effect::AlphaOutline {
                    radius_px: 3,
                    threshold: 0.5,
                    color: BLACK,
                    placement: rve_scene::OutlinePlacement::Outside,
                };
                let shadow = Effect::DropShadow {
                    offset: [0.0, 4.0],
                    sigma: 4.0,
                    color: [0.0, 0.0, 0.0, 0.8],
                };
                // (effects, karaoke active colour); captions stay white, upcoming words dim.
                let (effects, active) = match preset.as_str() {
                    "plain" => (vec![], WHITE),
                    "outline" => (vec![outline], WHITE),
                    "shadow" => (vec![shadow], WHITE),
                    "glow" => (
                        vec![Effect::Glow {
                            sigma: 8.0,
                            color: WHITE,
                            intensity: 1.0,
                        }],
                        WHITE,
                    ),
                    "highlight" => (vec![outline, shadow], YELLOW),
                    _ => {
                        return Err(invalid(
                            "caption preset must be plain, outline, shadow, glow or highlight",
                        ));
                    }
                };
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                layer.color = WHITE;
                layer.effects = effects;
                if let Some(karaoke) = &mut layer.karaoke {
                    karaoke.before_color = DIM;
                    karaoke.active_color = active;
                    karaoke.after_color = WHITE;
                }
            }
            EditOperation::SetScopedLayerMask {
                id,
                composition,
                mask,
            } => {
                // The selected visual owner's final validation checks version and references.
                scoped_layer_mut(&mut candidate, composition.as_deref(), id)?.mask =
                    Some(mask.as_ref().clone());
            }
            EditOperation::RemoveScopedLayerMask { id, composition } => {
                // Removal must not silently succeed when no mask exists.
                if scoped_layer_mut(&mut candidate, composition.as_deref(), id)?
                    .mask
                    .take()
                    .is_none()
                {
                    return Err(invalid(format!("layer {id:?} has no mask")));
                }
            }
            EditOperation::SetText { id, text } => {
                let index = unique_layer_index(&candidate, id)?;
                match &mut candidate.layers[index].content {
                    Content::Text { text: existing, .. } => *existing = text.clone(),
                    _ => return Err(invalid(format!("layer {id:?} is not text content"))),
                }
            }
            EditOperation::SetScopedText {
                id,
                composition,
                mask,
                text,
            } => {
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                // A requested mask must exist; never silently edit main content instead.
                let content = if *mask {
                    &mut layer
                        .mask
                        .as_mut()
                        .ok_or_else(|| invalid(format!("layer {id:?} has no mask")))?
                        .content
                } else {
                    &mut layer.content
                };
                match content {
                    Content::Text { text: existing, .. } => *existing = text.clone(),
                    _ => return Err(invalid(format!("layer {id:?} is not text content"))),
                }
            }
            EditOperation::ReplaceLayerContent { id, content } => {
                let index = unique_layer_index(&candidate, id)?;
                // Final scene admission validates referenced assets and version gates.
                candidate.layers[index].content = content.as_ref().clone();
            }
            EditOperation::ReplaceScopedLayerContent {
                id,
                composition,
                mask,
                content,
            } => {
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                // Do not fall back to layer content when the requested mask is absent.
                if *mask {
                    layer
                        .mask
                        .as_mut()
                        .ok_or_else(|| invalid(format!("layer {id:?} has no mask")))?
                        .content = content.as_ref().clone();
                } else {
                    layer.content = content.as_ref().clone();
                }
                // Final scene admission checks references, cycles and version gates.
            }
            EditOperation::SetLayerWindow {
                id,
                start_frame,
                end_frame,
            } => {
                let index = unique_layer_index(&candidate, id)?;
                candidate.layers[index].start_frame = *start_frame;
                candidate.layers[index].end_frame = *end_frame;
            }
            EditOperation::SetScopedLayerWindow {
                id,
                composition,
                start_frame,
                end_frame,
            } => {
                // The final validation uses the selected owner's local duration.
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                layer.start_frame = *start_frame;
                layer.end_frame = *end_frame;
            }
            EditOperation::SetScopedLayerTimeline {
                id,
                composition,
                timeline,
            } => {
                // Final admission checks the owner's timeline and schema limits.
                scoped_layer_mut(&mut candidate, composition.as_deref(), id)?.timeline =
                    Some(timeline.clone());
            }
            EditOperation::RemoveScopedLayerTimeline { id, composition } => {
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                // Missing timelines are errors so repeated operations cannot silently succeed.
                if layer.timeline.take().is_none() {
                    return Err(invalid(format!("layer {id:?} has no timeline")));
                }
            }
            EditOperation::AddScopedDissolve {
                composition,
                outgoing,
                incoming,
                start_frame,
                end_frame,
            } => {
                add_scoped_dissolve(
                    &mut candidate,
                    composition.as_deref(),
                    outgoing,
                    incoming,
                    *start_frame,
                    *end_frame,
                )?;
            }
            EditOperation::SetDuration { duration_frames } => {
                candidate.duration_frames = *duration_frames;
            }
            EditOperation::ReplaceAudio { audio } => {
                candidate.audio = Some(audio.as_ref().clone());
            }
            EditOperation::RemoveAudio {} => {
                if candidate.audio.take().is_none() {
                    return Err(invalid("scene has no audio timeline to remove"));
                }
            }
            EditOperation::AddAudioAsset { asset } => {
                let audio = audio_timeline_mut(&mut candidate)?;
                if entry_index(audio.assets.iter().map(|item| item.id.as_str()), &asset.id)?
                    .is_some()
                {
                    return Err(invalid(format!(
                        "audio asset ID {:?} already exists",
                        asset.id
                    )));
                }
                audio.assets.push(asset.clone());
            }
            EditOperation::ReplaceAudioAsset { asset } => {
                let audio = audio_timeline_mut(&mut candidate)?;
                let index = existing_entry(
                    entry_index(audio.assets.iter().map(|item| item.id.as_str()), &asset.id)?,
                    &asset.id,
                )?;
                audio.assets[index] = asset.clone();
            }
            EditOperation::RemoveAudioAsset { id } => {
                let audio = audio_timeline_mut(&mut candidate)?;
                let index = existing_entry(
                    entry_index(audio.assets.iter().map(|item| item.id.as_str()), id)?,
                    id,
                )?;
                audio.assets.remove(index);
            }
            EditOperation::AddAudioTrack { track } => {
                let audio = audio_timeline_mut(&mut candidate)?;
                if entry_index(audio.tracks.iter().map(|item| item.id.as_str()), &track.id)?
                    .is_some()
                {
                    return Err(invalid(format!(
                        "audio track ID {:?} already exists",
                        track.id
                    )));
                }
                audio.tracks.push(track.as_ref().clone());
            }
            EditOperation::ReplaceAudioTrack { track } => {
                let audio = audio_timeline_mut(&mut candidate)?;
                let index = existing_entry(
                    entry_index(audio.tracks.iter().map(|item| item.id.as_str()), &track.id)?,
                    &track.id,
                )?;
                audio.tracks[index] = track.as_ref().clone();
            }
            EditOperation::RemoveAudioTrack { id } => {
                let audio = audio_timeline_mut(&mut candidate)?;
                let index = existing_entry(
                    entry_index(audio.tracks.iter().map(|item| item.id.as_str()), id)?,
                    id,
                )?;
                audio.tracks.remove(index);
            }
            EditOperation::AddAsset { asset } => {
                if entry_index(
                    candidate.assets.iter().map(|item| item.id.as_str()),
                    &asset.id,
                )?
                .is_some()
                {
                    return Err(invalid(format!("asset ID {:?} already exists", asset.id)));
                }
                candidate.assets.push(asset.clone());
            }
            EditOperation::ReplaceAsset { asset } => {
                let index = existing_entry(
                    entry_index(
                        candidate.assets.iter().map(|item| item.id.as_str()),
                        &asset.id,
                    )?,
                    &asset.id,
                )?;
                candidate.assets[index] = asset.clone();
            }
            EditOperation::RemoveAsset { id } => {
                let index = existing_entry(
                    entry_index(candidate.assets.iter().map(|item| item.id.as_str()), id)?,
                    id,
                )?;
                candidate.assets.remove(index);
            }
            EditOperation::AddFont { font } => {
                if entry_index(
                    candidate.fonts.iter().map(|item| item.id.as_str()),
                    &font.id,
                )?
                .is_some()
                {
                    return Err(invalid(format!("font ID {:?} already exists", font.id)));
                }
                candidate.fonts.push(font.clone());
            }
            EditOperation::ReplaceFont { font } => {
                let index = existing_entry(
                    entry_index(
                        candidate.fonts.iter().map(|item| item.id.as_str()),
                        &font.id,
                    )?,
                    &font.id,
                )?;
                candidate.fonts[index] = font.clone();
            }
            EditOperation::RemoveFont { id } => {
                let index = existing_entry(
                    entry_index(candidate.fonts.iter().map(|item| item.id.as_str()), id)?,
                    id,
                )?;
                candidate.fonts.remove(index);
            }
            EditOperation::AddComposition { composition } => {
                append_compositions(&mut candidate, std::slice::from_ref(composition.as_ref()))?;
            }
            EditOperation::AddCompositions { compositions } => {
                append_compositions(&mut candidate, compositions)?;
            }
            EditOperation::ReplaceComposition { composition } => {
                let index = existing_entry(
                    entry_index(
                        candidate.compositions.iter().map(|item| item.id.as_str()),
                        &composition.id,
                    )?,
                    &composition.id,
                )?;
                // Preserve the target ID and validate all instances against the new definition.
                candidate.compositions[index] = composition.as_ref().clone();
            }
            EditOperation::RemoveComposition { id } => {
                let index = existing_entry(
                    entry_index(
                        candidate.compositions.iter().map(|item| item.id.as_str()),
                        id,
                    )?,
                    id,
                )?;
                candidate.compositions.remove(index);
            }
            EditOperation::ReplaceNativeTextureBindings {
                id,
                composition,
                mask,
                textures,
            } => {
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                let content = if *mask {
                    &mut layer
                        .mask
                        .as_mut()
                        .ok_or_else(|| invalid(format!("layer {id:?} has no mask")))?
                        .content
                } else {
                    &mut layer.content
                };
                match content {
                    Content::Scene3dTextured {
                        textures: current, ..
                    } => {
                        // Replace the snapshot; final scene admission checks all UV and asset references.
                        *current = Arc::new(textures.as_ref().clone());
                    }
                    _ => {
                        return Err(invalid(format!(
                            "layer {id:?} is not textured native 3D content"
                        )));
                    }
                }
            }
            EditOperation::SetNativeMaterialTexture {
                id,
                composition,
                mask,
                material,
                asset,
            } => {
                if asset.is_empty() || asset.len() > 128 {
                    return Err(invalid("native texture asset ID must have 1..=128 bytes"));
                }
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                let content = if *mask {
                    &mut layer
                        .mask
                        .as_mut()
                        .ok_or_else(|| invalid(format!("layer {id:?} has no mask")))?
                        .content
                } else {
                    &mut layer.content
                };
                let Content::Scene3dTextured { textures, .. } = content else {
                    return Err(invalid(format!(
                        "layer {id:?} is not textured native 3D content"
                    )));
                };
                let index = existing_entry(
                    entry_index(
                        textures
                            .materials
                            .iter()
                            .map(|binding| binding.material.as_str()),
                        material,
                    )?,
                    material,
                )?;
                if textures.materials[index].asset != *asset {
                    // Reserve room for a bounded replacement string as well as any shared clone.
                    let clone_bytes = if Arc::strong_count(textures) > 1 {
                        texture_clone_bytes(textures)?
                    } else {
                        0
                    };
                    let next = native_clone_bytes
                        .checked_add(clone_bytes)
                        .and_then(|n| n.checked_add(256))
                        .ok_or_else(|| invalid("native edit clone byte count overflow"))?;
                    let limits = rve_scene::ResourceLimits::default();
                    if next > limits.max_scene3d_source_bytes.min(limits.max_scene_bytes) {
                        return Err(invalid("native edit copy-on-write budget exceeded"));
                    }
                    native_clone_bytes = next;
                    Arc::make_mut(textures).materials[index]
                        .asset
                        .clone_from(asset);
                }
            }
            EditOperation::SetNativeNormalScale {
                id,
                composition,
                mask,
                material,
                scale,
            } => {
                // Reject invalid intermediate edits even if a later operation would undo them.
                if !scale.is_finite() || !(-1_048_576.0..=1_048_576.0).contains(scale) {
                    return Err(invalid(
                        "native normal scale must be finite and within -1048576..=1048576",
                    ));
                }
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                let content = if *mask {
                    &mut layer
                        .mask
                        .as_mut()
                        .ok_or_else(|| invalid(format!("layer {id:?} has no mask")))?
                        .content
                } else {
                    &mut layer.content
                };
                let Content::Scene3dTextured { textures, .. } = content else {
                    return Err(invalid(format!(
                        "layer {id:?} is not inline textured native 3D content"
                    )));
                };
                existing_entry(
                    entry_index(
                        textures
                            .normal_maps
                            .iter()
                            .map(|binding| binding.material.as_str()),
                        material,
                    )?,
                    material,
                )?;
                let native = native_content_mut(content, id, &mut native_clone_bytes)?;
                let index = existing_entry(
                    entry_index(
                        native.materials.iter().map(|item| item.id.as_str()),
                        material,
                    )?,
                    material,
                )?;
                let pbr = native.materials[index].pbr.as_mut().ok_or_else(|| {
                    invalid(format!("native material {material:?} does not use PBR"))
                })?;
                pbr.normal_scale = *scale;
            }
            EditOperation::SetNativeEnvironment {
                id,
                composition,
                mask,
                asset,
            } => {
                if candidate.schema_version < 35 {
                    return Err(invalid("native environment edits require Scene35"));
                }
                // Leave declaration lookup to final validation so a batch can also add the HDR.
                if asset
                    .as_ref()
                    .is_some_and(|id| id.is_empty() || id.len() > 128)
                {
                    return Err(invalid(
                        "native environment asset ID must contain 1–128 bytes",
                    ));
                }
                scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?
                .environment_asset
                .clone_from(asset);
            }
            EditOperation::ReplaceNativeCamera { id, camera } => {
                native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?.camera =
                    camera.as_ref().clone();
            }
            EditOperation::ReplaceScopedNativeCamera {
                id,
                composition,
                mask,
                camera,
            } => {
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                // An explicit mask selector cannot fall back to the layer content.
                let content = if *mask {
                    &mut layer
                        .mask
                        .as_mut()
                        .ok_or_else(|| invalid(format!("layer {id:?} has no mask")))?
                        .content
                } else {
                    &mut layer.content
                };
                native_content_mut(content, id, &mut native_clone_bytes)?.camera =
                    camera.as_ref().clone();
            }
            EditOperation::AddNativeLight { id, light } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                add_native_light(native, light)?;
            }
            EditOperation::AddScopedNativeLight {
                id,
                composition,
                mask,
                light,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                add_native_light(native, light)?;
            }
            EditOperation::ReplaceNativeLight { id, light } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                replace_native_light(native, light)?;
            }
            EditOperation::ReplaceScopedNativeLight {
                id,
                composition,
                mask,
                light,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                replace_native_light(native, light)?;
            }
            EditOperation::RemoveNativeLight { id, light_id } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                remove_native_light(native, light_id)?;
            }
            EditOperation::RemoveScopedNativeLight {
                id,
                composition,
                mask,
                light_id,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                remove_native_light(native, light_id)?;
            }
            EditOperation::SetNativeLightPositionTrack {
                id,
                composition,
                mask,
                light_id,
                track,
            } => {
                if track.keyframes.len() as u64
                    > rve_scene::scene3d::SourceLimits3d::default().max_animation_keys
                {
                    return Err(invalid(
                        "native light position track exceeds the animation key limit",
                    ));
                }
                let tracks = light_position_tracks_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    light_id,
                    &mut native_clone_bytes,
                )?;
                if let Some(existing) = tracks.iter_mut().find(|item| item.axis == track.axis) {
                    *existing = track.clone();
                } else {
                    tracks
                        .try_reserve(1)
                        .map_err(|_| invalid("native light position track allocation failed"))?;
                    tracks.push(track.clone());
                }
            }
            EditOperation::RemoveNativeLightPositionTrack {
                id,
                composition,
                mask,
                light_id,
                axis,
            } => {
                let tracks = light_position_tracks_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    light_id,
                    &mut native_clone_bytes,
                )?;
                let index = tracks
                    .iter()
                    .position(|item| item.axis == *axis)
                    .ok_or_else(|| invalid("native light position track was not found"))?;
                tracks.remove(index);
            }
            EditOperation::SetPhysicalNativeLens {
                id,
                composition,
                mask,
                use_center_samples,
                sensor_width_mm,
                focal_length_mm,
                f_number,
                millimeters_per_unit,
                focus_distance_mm,
                focus_object,
            } => {
                let physical = [
                    *sensor_width_mm,
                    *focal_length_mm,
                    *f_number,
                    *millimeters_per_unit,
                    *focus_distance_mm,
                ];
                if physical
                    .iter()
                    .any(|value| !value.is_finite() || *value <= 0.0)
                    || focus_distance_mm <= focal_length_mm
                {
                    return Err(invalid(
                        "lens dimensions, f-number and scene scale must be finite and positive; focus must exceed focal length",
                    ));
                }
                // Bound the target before cloning it into the copy-on-write scene.
                if focus_object.as_ref().is_some_and(|id| {
                    id.is_empty()
                        || id.len() > 128
                        || !id.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
                        })
                }) {
                    return Err(invalid("focus object must be a valid native object ID"));
                }
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                if native.width == 0 || native.height == 0 {
                    return Err(invalid("native camera viewport must be nonzero"));
                }
                // The horizontal sensor width determines vertical sensor size through the native viewport aspect.
                let half_angle_tangent = (sensor_width_mm / focal_length_mm)
                    * (f64::from(native.height) / f64::from(native.width))
                    * 0.5;
                let vertical_fov_degrees = (2.0 * half_angle_tangent.atan()).to_degrees();
                let aperture_radius = (focal_length_mm / f_number) * 0.5 / millimeters_per_unit;
                let focus_distance = focus_distance_mm / millimeters_per_unit;
                if !vertical_fov_degrees.is_finite()
                    || vertical_fov_degrees <= 0.0
                    || vertical_fov_degrees >= 180.0
                    || !aperture_radius.is_finite()
                    || aperture_radius <= 0.0
                    || !focus_distance.is_finite()
                    || focus_distance <= 0.0
                {
                    return Err(invalid(
                        "physical lens conversion is outside representable bounds",
                    ));
                }
                if *use_center_samples {
                    native.samples = rve_scene::scene3d::SpatialSamples3d::Center;
                }
                native.camera.projection = rve_scene::scene3d::Projection3d::Perspective {
                    vertical_fov_degrees,
                };
                // Omission restores static focus, so a previous tracking target cannot linger.
                native.camera.focus_object.clone_from(focus_object);
                native.camera.depth_of_field = Some(rve_scene::scene3d::DepthOfField3d {
                    aperture_radius,
                    focus_distance,
                    post_process: false,
                });
            }
            EditOperation::AddNativeObject { id, object } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                if entry_index(
                    native.objects.iter().map(|item| item.id.as_str()),
                    &object.id,
                )?
                .is_some()
                {
                    return Err(invalid(format!(
                        "native object {:?} already exists",
                        object.id
                    )));
                }
                // Reserve fallibly; final admission validates all cross-references and limits.
                native
                    .objects
                    .try_reserve(1)
                    .map_err(|_| invalid("native object allocation failed"))?;
                native.objects.push(object.as_ref().clone());
            }
            EditOperation::RemoveNativeObject { id, object_id } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                let index = existing_entry(
                    entry_index(
                        native.objects.iter().map(|item| item.id.as_str()),
                        object_id,
                    )?,
                    object_id,
                )?;
                native.objects.remove(index);
            }
            EditOperation::AddScopedNativeObject {
                id,
                composition,
                mask,
                object,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                if entry_index(
                    native.objects.iter().map(|item| item.id.as_str()),
                    &object.id,
                )?
                .is_some()
                {
                    return Err(invalid(format!(
                        "native object {:?} already exists",
                        object.id
                    )));
                }
                // Final admission checks cross-references, texture bindings and total source limits.
                native
                    .objects
                    .try_reserve(1)
                    .map_err(|_| invalid("native object allocation failed"))?;
                native.objects.push(object.as_ref().clone());
            }
            EditOperation::RemoveScopedNativeObject {
                id,
                composition,
                mask,
                object_id,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                let index = existing_entry(
                    entry_index(
                        native.objects.iter().map(|item| item.id.as_str()),
                        object_id,
                    )?,
                    object_id,
                )?;
                // References may be removed later in this transaction; final validation is authoritative.
                native.objects.remove(index);
            }
            EditOperation::ReplaceNativeObject { id, object } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                let index = native
                    .objects
                    .iter()
                    .position(|item| item.id == object.id)
                    .ok_or_else(|| {
                        invalid(format!("native object {:?} was not found", object.id))
                    })?;
                native.objects[index] = object.as_ref().clone();
            }
            EditOperation::ReplaceScopedNativeObject {
                id,
                composition,
                mask,
                object,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                let index = existing_entry(
                    entry_index(
                        native.objects.iter().map(|item| item.id.as_str()),
                        &object.id,
                    )?,
                    &object.id,
                )?;
                // Preserve object identity; final validation checks its references and animation.
                native.objects[index] = object.as_ref().clone();
            }
            EditOperation::AddNativeMaterial { id, material } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                if entry_index(
                    native.materials.iter().map(|item| item.id.as_str()),
                    &material.id,
                )?
                .is_some()
                {
                    return Err(invalid(format!(
                        "native material {:?} already exists",
                        material.id
                    )));
                }
                // Multiple edits may temporarily leave references unresolved until final admission.
                native
                    .materials
                    .try_reserve(1)
                    .map_err(|_| invalid("native material allocation failed"))?;
                native.materials.push(material.as_ref().clone());
            }
            EditOperation::RemoveNativeMaterial { id, material_id } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                let index = existing_entry(
                    entry_index(
                        native.materials.iter().map(|item| item.id.as_str()),
                        material_id,
                    )?,
                    material_id,
                )?;
                native.materials.remove(index);
            }
            EditOperation::AddScopedNativeMaterial {
                id,
                composition,
                mask,
                material,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                if entry_index(
                    native.materials.iter().map(|item| item.id.as_str()),
                    &material.id,
                )?
                .is_some()
                {
                    return Err(invalid(format!(
                        "native material {:?} already exists",
                        material.id
                    )));
                }
                // Final admission checks cross-references, texture bindings and total source limits.
                native
                    .materials
                    .try_reserve(1)
                    .map_err(|_| invalid("native material allocation failed"))?;
                native.materials.push(material.as_ref().clone());
            }
            EditOperation::RemoveScopedNativeMaterial {
                id,
                composition,
                mask,
                material_id,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                let index = existing_entry(
                    entry_index(
                        native.materials.iter().map(|item| item.id.as_str()),
                        material_id,
                    )?,
                    material_id,
                )?;
                // References may be removed later in this transaction; final validation is authoritative.
                native.materials.remove(index);
            }
            EditOperation::ReplaceNativeMaterial { id, material } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                let index = native
                    .materials
                    .iter()
                    .position(|item| item.id == material.id)
                    .ok_or_else(|| {
                        invalid(format!("native material {:?} was not found", material.id))
                    })?;
                native.materials[index] = material.as_ref().clone();
            }
            EditOperation::ReplaceScopedNativeMaterial {
                id,
                composition,
                mask,
                material,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                let index = existing_entry(
                    entry_index(
                        native.materials.iter().map(|item| item.id.as_str()),
                        &material.id,
                    )?,
                    &material.id,
                )?;
                // Texture bindings remain attached and are checked with the final scene.
                native.materials[index] = material.as_ref().clone();
            }
            EditOperation::AddNativeMesh { id, mesh } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                if entry_index(native.meshes.iter().map(|item| item.id.as_str()), &mesh.id)?
                    .is_some()
                {
                    return Err(invalid(format!("native mesh {:?} already exists", mesh.id)));
                }
                // The request has already passed its byte bound; source admission checks the result.
                native
                    .meshes
                    .try_reserve(1)
                    .map_err(|_| invalid("native mesh allocation failed"))?;
                native.meshes.push(mesh.as_ref().clone());
            }
            EditOperation::RemoveNativeMesh { id, mesh_id } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                let index = existing_entry(
                    entry_index(native.meshes.iter().map(|item| item.id.as_str()), mesh_id)?,
                    mesh_id,
                )?;
                native.meshes.remove(index);
            }
            EditOperation::AddScopedNativeMesh {
                id,
                composition,
                mask,
                mesh,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                if entry_index(native.meshes.iter().map(|item| item.id.as_str()), &mesh.id)?
                    .is_some()
                {
                    return Err(invalid(format!("native mesh {:?} already exists", mesh.id)));
                }
                // Final admission checks cross-references, texture bindings and total source limits.
                native
                    .meshes
                    .try_reserve(1)
                    .map_err(|_| invalid("native mesh allocation failed"))?;
                native.meshes.push(mesh.as_ref().clone());
            }
            EditOperation::RemoveScopedNativeMesh {
                id,
                composition,
                mask,
                mesh_id,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                let index = existing_entry(
                    entry_index(native.meshes.iter().map(|item| item.id.as_str()), mesh_id)?,
                    mesh_id,
                )?;
                // References may be removed later in this transaction; final validation is authoritative.
                native.meshes.remove(index);
            }
            EditOperation::ReplaceNativeMesh { id, mesh } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                // Replace only an existing unambiguous mesh so every object retains its binding.
                let index = existing_entry(
                    entry_index(native.meshes.iter().map(|item| item.id.as_str()), &mesh.id)?,
                    &mesh.id,
                )?;
                // Final admission checks topology, skin data, source budgets and schema gates together.
                native.meshes[index] = mesh.as_ref().clone();
            }
            EditOperation::ReplaceScopedNativeMesh {
                id,
                composition,
                mask,
                mesh,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                let index = existing_entry(
                    entry_index(native.meshes.iter().map(|item| item.id.as_str()), &mesh.id)?,
                    &mesh.id,
                )?;
                // Final validation checks topology, skin and textured UV bindings.
                native.meshes[index] = mesh.as_ref().clone();
            }
            EditOperation::ReplaceNativeSkinJoint {
                id,
                mesh_id,
                joint_index,
                joint,
            } => {
                let native = native_scene_mut(&mut candidate, id, &mut native_clone_bytes)?;
                let mesh = native
                    .meshes
                    .iter_mut()
                    .find(|mesh| mesh.id == *mesh_id)
                    .ok_or_else(|| invalid(format!("native mesh {mesh_id:?} was not found")))?;
                // Keep edits inside an already declared skin; final admission checks the whole hierarchy.
                let rve_scene::scene3d::MeshSource3d::SkinnedIndexed { skin, .. } =
                    &mut mesh.source
                else {
                    return Err(invalid(format!("native mesh {mesh_id:?} is not skinned")));
                };
                let target = skin.joints.get_mut(*joint_index).ok_or_else(|| {
                    invalid(format!("skin joint index {joint_index} is out of bounds"))
                })?;
                *target = joint.as_ref().clone();
            }
            EditOperation::ReplaceScopedNativeSkinJoint {
                id,
                composition,
                mask,
                mesh_id,
                joint_index,
                joint,
            } => {
                let native = scoped_native_scene_mut(
                    &mut candidate,
                    composition.as_deref(),
                    id,
                    *mask,
                    &mut native_clone_bytes,
                )?;
                let index = existing_entry(
                    entry_index(native.meshes.iter().map(|mesh| mesh.id.as_str()), mesh_id)?,
                    mesh_id,
                )?;
                let rve_scene::scene3d::MeshSource3d::SkinnedIndexed { skin, .. } =
                    &mut native.meshes[index].source
                else {
                    return Err(invalid(format!("native mesh {mesh_id:?} is not skinned")));
                };
                let target = skin.joints.get_mut(*joint_index).ok_or_else(|| {
                    invalid(format!("skin joint index {joint_index} is out of bounds"))
                })?;
                // Preserve the rest of the skeleton and validate the full hierarchy afterward.
                *target = joint.as_ref().clone();
            }
            EditOperation::AddLayer { layer, index } => {
                if candidate
                    .layers
                    .iter()
                    .any(|existing| existing.id == layer.id)
                {
                    return Err(invalid(format!("layer ID {:?} already exists", layer.id)));
                }
                let insertion = index.unwrap_or(candidate.layers.len());
                if insertion > candidate.layers.len() {
                    return Err(invalid(format!(
                        "layer insertion index {insertion} is out of bounds"
                    )));
                }
                candidate.layers.insert(insertion, layer.as_ref().clone());
            }
            EditOperation::RemoveLayer { id } => {
                let index = unique_layer_index(&candidate, id)?;
                candidate.layers.remove(index);
            }
            EditOperation::MoveLayer { id, index } => {
                let old_index = unique_layer_index(&candidate, id)?;
                if *index >= candidate.layers.len() {
                    return Err(invalid(format!(
                        "layer destination index {index} is out of bounds"
                    )));
                }
                // The destination is an index in the final layer order.
                let layer = candidate.layers.remove(old_index);
                candidate.layers.insert(*index, layer);
            }
            EditOperation::AddScopedLayer {
                composition,
                layer,
                index,
            } => {
                let layers = scoped_layers_mut(&mut candidate, composition.as_deref())?;
                if entry_index(layers.iter().map(|item| item.id.as_str()), &layer.id)?.is_some() {
                    return Err(invalid(format!("layer ID {:?} already exists", layer.id)));
                }
                let insertion = index.unwrap_or(layers.len());
                if insertion > layers.len() {
                    return Err(invalid(format!(
                        "layer insertion index {insertion} is out of bounds"
                    )));
                }
                layers.insert(insertion, layer.as_ref().clone());
            }
            EditOperation::RemoveScopedLayer { composition, id } => {
                let layers = scoped_layers_mut(&mut candidate, composition.as_deref())?;
                let index = existing_entry(
                    entry_index(layers.iter().map(|item| item.id.as_str()), id)?,
                    id,
                )?;
                layers.remove(index);
            }
            EditOperation::MoveScopedLayer {
                composition,
                id,
                index,
            } => {
                let layers = scoped_layers_mut(&mut candidate, composition.as_deref())?;
                let old_index = existing_entry(
                    entry_index(layers.iter().map(|item| item.id.as_str()), id)?,
                    id,
                )?;
                if *index >= layers.len() {
                    return Err(invalid(format!(
                        "layer destination index {index} is out of bounds"
                    )));
                }
                // Destination is measured after removal in the final order.
                let layer = layers.remove(old_index);
                layers.insert(*index, layer);
            }
            EditOperation::AddTrack { id, track } => {
                let index = unique_layer_index(&candidate, id)?;
                add_track(&mut candidate.layers[index], id, track)?;
            }
            EditOperation::ReplaceTrack { id, track } => {
                let index = unique_layer_index(&candidate, id)?;
                replace_track(&mut candidate.layers[index], id, track)?;
            }
            EditOperation::RemoveTrack { id, property } => {
                let index = unique_layer_index(&candidate, id)?;
                remove_track(&mut candidate.layers[index], id, *property)?;
            }
            EditOperation::AddScopedTrack {
                id,
                composition,
                track,
            } => {
                add_track(
                    scoped_layer_mut(&mut candidate, composition.as_deref(), id)?,
                    id,
                    track,
                )?;
            }
            EditOperation::ReplaceScopedTrack {
                id,
                composition,
                track,
            } => {
                replace_track(
                    scoped_layer_mut(&mut candidate, composition.as_deref(), id)?,
                    id,
                    track,
                )?;
            }
            EditOperation::RemoveScopedTrack {
                id,
                composition,
                property,
            } => {
                remove_track(
                    scoped_layer_mut(&mut candidate, composition.as_deref(), id)?,
                    id,
                    *property,
                )?;
            }
            EditOperation::AddScopedMaskTrack {
                id,
                composition,
                track,
            } => {
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                let tracks = mask_tracks_mut(layer, id)?;
                if mask_track_index(tracks, track.property)?.is_some() {
                    return Err(invalid(format!(
                        "mask animation property {:?} already exists on layer {id:?}",
                        track.property
                    )));
                }
                tracks.push(track.clone());
            }
            EditOperation::ReplaceScopedMaskTrack {
                id,
                composition,
                track,
            } => {
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                let tracks = mask_tracks_mut(layer, id)?;
                let index = mask_track_index(tracks, track.property)?.ok_or_else(|| {
                    invalid(format!(
                        "mask animation property {:?} was not found on layer {id:?}",
                        track.property
                    ))
                })?;
                tracks[index] = track.clone();
            }
            EditOperation::RemoveScopedMaskTrack {
                id,
                composition,
                property,
            } => {
                let layer = scoped_layer_mut(&mut candidate, composition.as_deref(), id)?;
                let tracks = mask_tracks_mut(layer, id)?;
                let index = mask_track_index(tracks, *property)?.ok_or_else(|| {
                    invalid(format!(
                        "mask animation property {property:?} was not found on layer {id:?}"
                    ))
                })?;
                tracks.remove(index);
            }
        }
    }

    // Keep the source schema unchanged even as the scene validator checks every edited field.
    debug_assert_eq!(candidate.schema_version, scene.schema_version);
    super::validate(&candidate)?;
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Scene {
        rve_scene::parse_scene_bytes(include_bytes!("../../../examples/rig-cue/scene.json"))
            .unwrap()
    }

    #[test]
    fn native_environment_edits_bind_declared_hdr_and_require_explicit_removal() {
        let mut source: Scene = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../examples/native3d-orbit/scene.json"
        ))
        .unwrap();
        source.schema_version = 35;
        let edit = |scene: &Scene, ops: serde_json::Value| {
            let json =
                serde_json::to_vec(&serde_json::json!({"version":1, "operations":ops})).unwrap();
            apply_edit_operations(scene, &parse_edit_request(&json)?)
        };
        let binding = serde_json::json!({"type":"set_native_environment","id":"native-geometry","asset":"sky"});
        let declare = serde_json::json!({"type":"add_asset","asset":{"id":"sky","kind":"hdr","path":"sky.hdr"}});
        let remove = serde_json::json!({"type":"remove_asset","id":"sky"});
        let clear = serde_json::json!({"type":"set_native_environment","id":"native-geometry","asset":null});
        // Validation sees the finished transaction, including a later asset declaration.
        let bound = edit(&source, serde_json::json!([binding, declare])).unwrap();
        let Content::Scene3d { scene } = &bound.layers[0].content else {
            panic!("native fixture")
        };
        assert_eq!(scene.environment_asset.as_deref(), Some("sky"));
        let cleared = edit(&bound, serde_json::json!([remove, clear])).unwrap();
        assert_eq!(source, cleared);
        assert!(edit(&source, serde_json::json!([binding])).is_err());
        assert!(edit(&bound, serde_json::json!([remove])).is_err());
        let mut wrong = declare.clone();
        wrong["asset"]["kind"] = serde_json::json!("png");
        wrong["asset"]["path"] = serde_json::json!("sky.png");
        assert!(edit(&source, serde_json::json!([wrong, binding])).is_err());
        assert!(
            edit(
                &bound,
                serde_json::json!([{"type":"set_native_environment","id":"native-geometry"}])
            )
            .is_err()
        );
        source.schema_version = 34;
        assert!(edit(&source, serde_json::json!([clear])).is_err());
    }

    #[test]
    fn physical_native_lens_converts_units_and_rejects_invalid_inputs() {
        use rve_scene::scene3d::{Projection3d, SpatialSamples3d};
        let mut source: Scene = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../examples/native3d-orbit/scene.json"
        ))
        .unwrap();
        source.schema_version = 35;
        let Content::Scene3d { scene } = &mut source.layers[0].content else {
            panic!("fixture must contain native 3D")
        };
        Arc::make_mut(scene).samples = SpatialSamples3d::Center;
        let original = source.clone();
        let operation = EditOperation::SetPhysicalNativeLens {
            id: "native-geometry".into(),
            composition: None,
            mask: false,
            use_center_samples: false,
            sensor_width_mm: 36.0,
            focal_length_mm: 50.0,
            f_number: 2.0,
            millimeters_per_unit: 1000.0,
            focus_distance_mm: 1000.0,
            focus_object: None,
        };
        let request = EditRequest {
            version: EDIT_REQUEST_VERSION,
            operations: vec![operation.clone()],
        };
        let edited = apply_edit_operations(&source, &request).unwrap();
        let mut fixed = source.clone();
        let Content::Scene3d { scene } = &mut fixed.layers[0].content else {
            panic!("fixture")
        };
        Arc::make_mut(scene).samples = SpatialSamples3d::Fixed4;
        assert!(apply_edit_operations(&fixed, &request).is_err());
        let mut explicit = request.clone();
        if let EditOperation::SetPhysicalNativeLens {
            use_center_samples, ..
        } = &mut explicit.operations[0]
        {
            *use_center_samples = true;
        }
        assert_eq!(apply_edit_operations(&fixed, &explicit).unwrap(), edited);
        let Content::Scene3d { scene } = &edited.layers[0].content else {
            panic!("native layer")
        };
        let Projection3d::Perspective {
            vertical_fov_degrees,
        } = scene.camera.projection
        else {
            panic!("perspective camera")
        };
        let expected = (2.0_f64 * (20.25_f64 / 100.0).atan()).to_degrees();
        assert!((vertical_fov_degrees - expected).abs() < 1e-12);
        let lens = scene.camera.depth_of_field.unwrap();
        assert!((lens.aperture_radius - 0.0125).abs() < 1e-12);
        assert_eq!(lens.focus_distance, 1.0);
        assert_eq!(source, original);
        for (scale, focus) in [
            (0.0, 1000.0),
            (f64::INFINITY, 1000.0),
            (1000.0, 50.0),
            (1000.0, 25_000.0),
        ] {
            let mut bad = operation.clone();
            if let EditOperation::SetPhysicalNativeLens {
                millimeters_per_unit,
                focus_distance_mm,
                ..
            } = &mut bad
            {
                *millimeters_per_unit = scale;
                *focus_distance_mm = focus;
            }
            assert!(
                apply_edit_operations(
                    &source,
                    &EditRequest {
                        version: EDIT_REQUEST_VERSION,
                        operations: vec![bad]
                    }
                )
                .is_err()
            );
            assert_eq!(source, original);
        }
    }

    #[test]
    fn edit_is_ordered_and_does_not_mutate_source() {
        let scene = fixture();
        let id = scene.layers[0].id.clone();
        let request = EditRequest {
            version: EDIT_REQUEST_VERSION,
            operations: vec![
                EditOperation::SetLayerColor {
                    id: id.clone(),
                    color: [0.2, 0.3, 0.4, 1.0],
                },
                EditOperation::MoveLayer { id, index: 0 },
            ],
        };
        let edited = apply_edit_operations(&scene, &request).unwrap();
        assert_eq!(edited.layers[0].color, [0.2, 0.3, 0.4, 1.0]);
        assert_ne!(edited.layers[0].color, scene.layers[0].color);
        assert_eq!(edited.schema_version, scene.schema_version);
    }

    #[test]
    fn failed_later_operation_rolls_back_entire_request() {
        let scene = fixture();
        let original = scene.clone();
        let request = EditRequest {
            version: EDIT_REQUEST_VERSION,
            operations: vec![
                EditOperation::SetLayerColor {
                    id: scene.layers[0].id.clone(),
                    color: [0.2, 0.3, 0.4, 1.0],
                },
                EditOperation::RemoveLayer {
                    id: "missing".into(),
                },
            ],
        };
        assert!(apply_edit_operations(&scene, &request).is_err());
        assert_eq!(scene, original);
    }

    #[test]
    fn request_rejects_unknown_fields() {
        let json = r#"{"version":1,"operations":[{"type":"remove_layer","id":"a","extra":true}]}"#;
        assert!(serde_json::from_str::<EditRequest>(json).is_err());
    }

    #[test]
    fn exact_request_parser_enforces_byte_limit_and_rejects_unknown_fields() {
        // Typed parsing avoids a Value round trip and never accepts oversized requests.
        let invalid = br#"{"version":1,"operations":[],"extra":true}"#;
        assert!(parse_edit_request(invalid).is_err());
        assert!(parse_edit_request(&vec![b' '; 1024 * 1024 + 1]).is_err());
        let valid = br#"{"version":1,"operations":[{"type":"set_layer_color","id":"x","color":[0.1,0.2,0.3,1.0]}]}"#;
        assert_eq!(parse_edit_request(valid).unwrap().operations.len(), 1);
    }

    #[test]
    fn exact_request_parser_corrects_tagged_f32_double_rounding() {
        // This decimal lies just above the midpoint of two adjacent f32 values.
        let request = br#"{"version":1,"operations":[{"type":"set_layer_color","id":"x","color":[0.500000029802322387695312500000000001,0,0,1]}]}"#;
        let parsed = parse_edit_request(request).unwrap();
        let EditOperation::SetLayerColor { color, .. } = &parsed.operations[0] else {
            panic!("wrong operation")
        };
        assert_eq!(color[0].to_bits(), 0x3f000001);
    }

    #[test]
    fn exact_request_parser_preserves_f64_while_correcting_f32() {
        // Both fields share an ambiguous token but retain their declared numeric types.
        let token = "0.500000029802322387695312500000000001";
        let input = format!(
            r#"{{"version":1,"operations":[{{"type":"set_layer_color","id":"x","color":[{token},0,0,1]}},{{"type":"set_layer_transform","id":"x","transform":{{"x":{token},"y":0,"scale_x":1,"scale_y":1,"rotation_degrees":0,"opacity":1}}}}]}}"#
        );
        let parsed = parse_edit_request(input.as_bytes()).unwrap();
        let EditOperation::SetLayerColor { color, .. } = &parsed.operations[0] else {
            panic!("wrong operation")
        };
        let EditOperation::SetLayerTransform { transform, .. } = &parsed.operations[1] else {
            panic!("wrong operation")
        };
        assert_eq!(color[0].to_bits(), 0x3f000001);
        assert_eq!(
            transform.x.to_bits(),
            token.parse::<f64>().unwrap().to_bits()
        );
    }

    #[test]
    fn layer_window_requires_end_even_when_it_is_null() {
        // An omitted end must not silently turn a bounded layer into a full-length layer.
        let missing =
            br#"{"version":1,"operations":[{"type":"set_layer_window","id":"x","start_frame":0}]}"#;
        let explicit = br#"{"version":1,"operations":[{"type":"set_layer_window","id":"x","start_frame":0,"end_frame":null}]}"#;
        assert!(parse_edit_request(missing).is_err());
        assert!(parse_edit_request(explicit).is_ok());
    }

    #[test]
    fn request_bounds_are_enforced() {
        let scene = fixture();
        let request = EditRequest {
            version: EDIT_REQUEST_VERSION,
            operations: vec![
                EditOperation::RemoveLayer {
                    id: "missing".into()
                };
                MAX_EDIT_OPERATIONS + 1
            ],
        };
        assert!(apply_edit_operations(&scene, &request).is_err());
    }
}
