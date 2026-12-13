//! In-process conversion reuse for captured, self-contained GLB inputs.
// This cache does not publish assets, select scene policy, or replace source bytes.
use crate::{
    ConvertLimits, GltfAnimationSelection, GltfConversion, GltfImportOptions, ImportError,
    ImportReport, convert_gltf_with_options, inspect_embedded_glb,
};
use std::{
    mem::{align_of, size_of},
    sync::{Arc, Mutex},
};

/// Immutable captured source, report and conversion; scene assembly remains caller-owned.
#[derive(Debug, Clone)]
pub struct PreparedModel {
    pub source: Arc<[u8]>,
    pub report: ImportReport,
    pub conversion: GltfConversion,
}

pub struct PreparedModelLease {
    pub model: Arc<PreparedModel>,
    pub cache_hit: bool,
    /// Retained payload charge, including spare capacities; excludes allocator bookkeeping.
    pub owned_bytes: u64,
}
impl PreparedModelLease {
    /// Move uncached results; copying cached geometry is required for mutable scene ownership.
    pub fn into_owned(self) -> PreparedModel {
        Arc::try_unwrap(self.model).unwrap_or_else(|shared| (*shared).clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    digest: [u8; 32],
    options: GltfImportOptions,
    limits: ConvertLimits,
    textures: bool,
    animated: bool,
}

struct Entry {
    key: Key,
    model: Arc<PreparedModel>,
    bytes: u64,
}
#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    bytes: u64,
}

/// Bounded FIFO by successful insertion order; hits do not change eviction order.
///
/// The mutex serializes lookup/conversion/admission, avoiding duplicate conversions
/// for simultaneous identical inputs. A poisoned mutex fails closed. Limits bound
/// cache-retained bytes, not caller leases, conversion scratch, or allocator metadata.
/// No global instance or default rendering behavior is introduced.
pub struct PreparedModelCache {
    max_entries: usize,
    max_bytes: u64,
    state: Mutex<State>,
}
impl PreparedModelCache {
    pub fn new(max_entries: usize, max_bytes: u64) -> Self {
        Self {
            max_entries,
            max_bytes,
            state: Mutex::new(State::default()),
        }
    }

    /// Convert only captured embedded GLB bytes; URI resources cannot affect cache identity.
    pub fn prepare_static_embedded_glb(
        &self,
        source: Arc<[u8]>,
        limits: &ConvertLimits,
        options: &GltfImportOptions,
    ) -> Result<PreparedModelLease, ImportError> {
        self.prepare_embedded(source, limits, options, false, false)
    }

    /// Admit embedded opaque PNG base-color textures with exact native sampler semantics.
    /// The captured PNG sidecars and bindings remain part of the returned conversion.
    pub fn prepare_static_embedded_textured_glb(
        &self,
        source: Arc<[u8]>,
        limits: &ConvertLimits,
        options: &GltfImportOptions,
    ) -> Result<PreparedModelLease, ImportError> {
        self.prepare_embedded(source, limits, options, true, false)
    }

    /// Prepare one explicitly selected clip on the caller's bounded frame grid.
    /// The immutable source and any embedded PNGs remain in the returned lease.
    pub fn prepare_animated_embedded_textured_glb(
        &self,
        source: Arc<[u8]>,
        limits: &ConvertLimits,
        options: &GltfImportOptions,
    ) -> Result<PreparedModelLease, ImportError> {
        if !matches!(options.animation, GltfAnimationSelection::Index(_)) {
            return Err(ImportError::Unsupported(
                "prepared animated GLB requires an explicitly selected clip index".into(),
            ));
        }
        self.prepare_embedded(source, limits, options, true, true)
    }

    fn prepare_embedded(
        &self,
        source: Arc<[u8]>,
        limits: &ConvertLimits,
        options: &GltfImportOptions,
        textures: bool,
        animated: bool,
    ) -> Result<PreparedModelLease, ImportError> {
        // A caller can tighten the single-file staging cap. Apply both before hashing.
        let byte_limit = limits.max_bytes.min(crate::MAX_STAGED_GLB_BYTES);
        if source.len() as u64 > byte_limit {
            return Err(ImportError::TooLarge { max: byte_limit });
        }
        let key = Key {
            digest: *blake3::hash(&source).as_bytes(),
            options: *options,
            limits: *limits,
            textures,
            animated,
        };
        let mut state = self
            .state
            .lock()
            .map_err(|_| ImportError::Limit("prepared model cache poisoned".into()))?;
        for entry in &state.entries {
            // Byte comparison makes even a hash collision unable to alias source authority.
            if entry.key == key && entry.model.source.as_ref() == source.as_ref() {
                return Ok(PreparedModelLease {
                    model: entry.model.clone(),
                    cache_hit: true,
                    owned_bytes: entry.bytes,
                });
            }
        }
        let report = if options.scene_lights {
            crate::inspect_embedded_glb_with_scene_lights(&source)?
        } else {
            inspect_embedded_glb(&source)?
        };
        // Animation and skins are not silently discarded, even for an explicit rest pose.
        if !report.is_supported()
            || (!textures && (report.textures != 0 || report.images != 0))
            || (!animated && (report.animations != 0 || report.skins != 0))
        {
            return Err(ImportError::Unsupported(
                if animated {
                    "prepared animated GLB requires supported self-contained input"
                } else if textures {
                    "prepared static GLB requires unanimated, unskinned supported input"
                } else {
                    "prepared static GLB requires untextured, unanimated, unskinned supported input"
                }
                .into(),
            ));
        }
        if textures && (report.textures != 0 || report.images != 0) {
            // Unused textures and images would disappear from the converted model.
            let document = crate::parse(&source)?.document;
            let mut used_textures = std::collections::BTreeSet::new();
            let mut used_images = std::collections::BTreeSet::new();
            for material in document.materials() {
                let pbr = material.pbr_metallic_roughness();
                let infos = [
                    pbr.base_color_texture(),
                    options
                        .metallic_roughness_pbr
                        .then(|| pbr.metallic_roughness_texture())
                        .flatten(),
                    options
                        .metallic_roughness_pbr
                        .then(|| material.emissive_texture())
                        .flatten(),
                ];
                for info in infos.into_iter().flatten() {
                    let texture = info.texture();
                    used_textures.insert(texture.index());
                    used_images.insert(texture.source().index());
                }
                if options.metallic_roughness_pbr
                    && let Some(info) = material.normal_texture()
                {
                    let texture = info.texture();
                    used_textures.insert(texture.index());
                    used_images.insert(texture.source().index());
                }
            }
            if used_textures.len() != report.textures || used_images.len() != report.images {
                return Err(ImportError::Unsupported(
                    "prepared GLB contains unused images or textures".into(),
                ));
            }
        }
        let conversion = convert_gltf_with_options(
            &source,
            limits,
            &mut |_| Err("prepared GLB cache cannot resolve external resources".into()),
            options,
        )?;
        // Frame-grid sampling is the same explicit approximation as an expanded import.
        // Other warnings can indicate lost source data or unsupported sampling semantics.
        let accepted_animation_warning = |warning: &str| {
            animated
                && matches!(
                    warning,
                    "animation is sampled on output frames; subframe interpolation is approximate"
                        | "world bounds cover sampled integer frames; between-frame extrema are not bounded"
                )
        };
        if (!textures
            && (!conversion.asset_files.is_empty()
                || !conversion.texture_materials.is_empty()
                || !conversion.texture_metallic_roughness.is_empty()
                || !conversion.texture_emissive.is_empty()
                || !conversion.texture_normal_maps.is_empty()))
            || conversion
                .model
                .warnings
                .iter()
                .any(|warning| !accepted_animation_warning(warning))
            || conversion
                .warnings
                .iter()
                .any(|warning| !accepted_animation_warning(warning))
            || (animated && conversion.animation.is_none())
        {
            return Err(ImportError::Unsupported(
                "prepared GLB requires exact material, geometry and sampler conversion".into(),
            ));
        }
        let prepared = PreparedModel {
            source,
            report,
            conversion,
        };
        let bytes = retained_bytes(&prepared)?;
        let model = Arc::new(prepared);
        if self.max_entries != 0 {
            // Reserve bounded entry metadata first; optional cache failure never loses a conversion.
            if state.entries.capacity() == 0 {
                let requested = (self.max_entries as u64).checked_mul(size_of::<Entry>() as u64);
                if requested.is_some_and(|overhead| {
                    overhead <= self.max_bytes && bytes <= self.max_bytes - overhead
                }) {
                    let mut entries = Vec::new();
                    if entries.try_reserve_exact(self.max_entries).is_ok() {
                        let overhead =
                            (entries.capacity() as u64).checked_mul(size_of::<Entry>() as u64);
                        if overhead.is_some_and(|overhead| {
                            overhead <= self.max_bytes && bytes <= self.max_bytes - overhead
                        }) {
                            state.entries = entries;
                        }
                    }
                }
            }
            let overhead = (state.entries.capacity() as u64).checked_mul(size_of::<Entry>() as u64);
            if state.entries.capacity() != 0
                && overhead.is_some_and(|overhead| {
                    overhead <= self.max_bytes && bytes <= self.max_bytes - overhead
                })
            {
                let available = self.max_bytes - overhead.unwrap_or(self.max_bytes);
                while state.entries.len() >= self.max_entries || state.bytes > available - bytes {
                    let removed = state.entries.remove(0);
                    state.bytes -= removed.bytes;
                }
                state.bytes += bytes;
                state.entries.push(Entry {
                    key,
                    model: model.clone(),
                    bytes,
                });
            }
        }
        Ok(PreparedModelLease {
            model,
            cache_hit: false,
            owned_bytes: bytes,
        })
    }

    /// Current retained count and charged bytes, including the allocated entry table.
    pub fn retained(&self) -> Result<(usize, u64), ImportError> {
        let state = self
            .state
            .lock()
            .map_err(|_| ImportError::Limit("prepared model cache poisoned".into()))?;
        let overhead = (state.entries.capacity() as u64)
            .checked_mul(size_of::<Entry>() as u64)
            .ok_or_else(|| ImportError::Limit("prepared cache metadata overflow".into()))?;
        Ok((
            state.entries.len(),
            state
                .bytes
                .checked_add(overhead)
                .ok_or_else(|| ImportError::Limit("prepared cache byte overflow".into()))?,
        ))
    }
}

fn add(total: &mut u64, value: usize) -> Result<(), ImportError> {
    *total = total
        .checked_add(value as u64)
        .ok_or_else(|| ImportError::Limit("prepared model byte overflow".into()))?;
    Ok(())
}
fn array<T>(total: &mut u64, values: &Vec<T>) -> Result<(), ImportError> {
    add(
        total,
        values
            .capacity()
            .checked_mul(size_of::<T>())
            .ok_or_else(|| ImportError::Limit("prepared model capacity overflow".into()))?,
    )
}
fn strings(total: &mut u64, values: &Vec<String>) -> Result<(), ImportError> {
    array(total, values)?;
    for value in values {
        add(total, value.capacity())?;
    }
    Ok(())
}
/// Charge actual heap capacities, plus inline owners and Arc reference-count headers.
fn retained_bytes(value: &PreparedModel) -> Result<u64, ImportError> {
    let mut total = 0;
    add(
        &mut total,
        size_of::<PreparedModel>() + 4 * size_of::<usize>(),
    )?;
    // Arc<[u8]> layouts may round the payload up to pointer alignment.
    let source_bytes = value
        .source
        .len()
        .checked_next_multiple_of(align_of::<usize>())
        .ok_or_else(|| ImportError::Limit("prepared source alignment overflow".into()))?;
    add(&mut total, source_bytes)?;
    let report = &value.report;
    add(&mut total, report.blake3.capacity())?;
    for values in [
        &report.extensions_used,
        &report.extensions_required,
        &report.warnings,
        &report.unsupported,
    ] {
        strings(&mut total, values)?;
    }
    let conversion = &value.conversion;
    if let Some(lights) = &conversion.scene_lights {
        array(&mut total, lights)?;
        for light in lights {
            add(&mut total, light.id.capacity())?;
            array(&mut total, &light.rotation_keys)?;
            array(&mut total, &light.position_tracks)?;
            for track in &light.position_tracks {
                array(&mut total, &track.keyframes)?;
            }
            array(&mut total, &light.intensity_keys)?;
        }
    }
    let model = &conversion.model;
    let model_bytes = rve_scene::scene3d_memory::model_parts_heap_bytes(
        &model.meshes,
        &model.materials,
        &model.objects,
        "prepared",
    )
    .map_err(|error| ImportError::Limit(error.to_string()))?;
    total = total
        .checked_add(model_bytes)
        .ok_or_else(|| ImportError::Limit("prepared model byte overflow".into()))?;
    array(&mut total, &model.mesh_uvs)?;
    for uv in &model.mesh_uvs {
        add(&mut total, uv.mesh.capacity())?;
        array(&mut total, &uv.uv)?;
        array(&mut total, &uv.tangents)?;
    }
    strings(&mut total, &model.warnings)?;
    strings(&mut total, &conversion.warnings)?;
    array(&mut total, &conversion.asset_files)?;
    for image in &conversion.asset_files {
        add(&mut total, image.id.capacity())?;
        array(&mut total, &image.png)?;
    }
    array(&mut total, &conversion.texture_materials)?;
    for binding in &conversion.texture_materials {
        add(&mut total, binding.material.capacity())?;
        add(&mut total, binding.asset.capacity())?;
    }
    array(&mut total, &conversion.texture_metallic_roughness)?;
    for binding in &conversion.texture_metallic_roughness {
        add(&mut total, binding.material.capacity())?;
        add(&mut total, binding.asset.capacity())?;
    }
    array(&mut total, &conversion.texture_emissive)?;
    for binding in &conversion.texture_emissive {
        add(&mut total, binding.material.capacity())?;
        add(&mut total, binding.asset.capacity())?;
    }
    array(&mut total, &conversion.texture_normal_maps)?;
    for binding in &conversion.texture_normal_maps {
        add(&mut total, binding.material.capacity())?;
        add(&mut total, binding.asset.capacity())?;
    }
    if let Some(animation) = &conversion.animation
        && let Some(name) = &animation.name
    {
        add(&mut total, name.capacity())?;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const TEXTURED: &[u8] = include_bytes!("../../../examples/gltf-import/static-textured.glb");
    const UNTEXTURED: &[u8] =
        include_bytes!("../../../fixtures/models/untextured-cube.glb");
    const ANIMATED: &[u8] = include_bytes!("../../../fixtures/models/quad.glb");

    fn options() -> GltfImportOptions {
        GltfImportOptions {
            animation: crate::GltfAnimationSelection::Rest,
            ..Default::default()
        }
    }

    fn altered(change: impl FnOnce(&mut Value, &mut Vec<u8>)) -> Arc<[u8]> {
        let length = u32::from_le_bytes(TEXTURED[12..16].try_into().unwrap()) as usize;
        let mut document: Value = serde_json::from_slice(&TEXTURED[20..20 + length]).unwrap();
        let mut binary = TEXTURED[28 + length..].to_vec();
        change(&mut document, &mut binary);
        document["buffers"][0]["byteLength"] = json!(binary.len());
        let mut json = serde_json::to_vec(&document).unwrap();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        while !binary.len().is_multiple_of(4) {
            binary.push(0);
        }
        let mut glb = Vec::new();
        glb.extend(b"glTF");
        glb.extend(2u32.to_le_bytes());
        glb.extend(((28 + json.len() + binary.len()) as u32).to_le_bytes());
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        glb.extend((binary.len() as u32).to_le_bytes());
        glb.extend(b"BIN\0");
        glb.extend(binary);
        glb.into()
    }

    #[test]
    fn punctual_staging_is_explicit_and_rejects_other_extension_sites() {
        let fixture = altered(|doc, _| {
            doc["extensionsUsed"] = json!(["KHR_lights_punctual"]);
            doc["extensions"] = json!({"KHR_lights_punctual":{"lights":[{"type":"point"}]}});
            doc["nodes"][0]["extensions"] = json!({"KHR_lights_punctual":{"light":0}});
        });
        assert!(inspect_embedded_glb(&fixture).is_err());
        assert!(crate::inspect_embedded_glb_with_scene_lights(&fixture).is_ok());
        let cache = PreparedModelCache::new(4, 16 * 1024 * 1024);
        let opts = GltfImportOptions {
            scene_lights: true,
            ..options()
        };
        let first = cache
            .prepare_static_embedded_textured_glb(fixture.clone(), &ConvertLimits::default(), &opts)
            .unwrap();
        assert_eq!(
            first.model.conversion.scene_lights.as_ref().unwrap().len(),
            1
        );
        assert!(!first.cache_hit);
        assert!(
            cache
                .prepare_static_embedded_textured_glb(fixture, &ConvertLimits::default(), &opts)
                .unwrap()
                .cache_hit
        );

        let nested = altered(|doc, _| {
            doc["extensionsUsed"] = json!(["KHR_lights_punctual"]);
            doc["materials"][0]["extensions"] = json!({"KHR_lights_punctual":{}});
        });
        assert!(crate::inspect_embedded_glb_with_scene_lights(&nested).is_err());
        let unknown = altered(|doc, _| {
            doc["extensionsUsed"] = json!(["KHR_lights_punctual", "EXT_unknown"]);
        });
        assert!(crate::inspect_embedded_glb_with_scene_lights(&unknown).is_err());

        let default_spot = altered(|doc, _| {
            doc["extensionsUsed"] = json!(["KHR_lights_punctual"]);
            doc["extensions"] = json!({"KHR_lights_punctual":{"lights":[{"type":"spot"}]}});
            doc["nodes"][0]["extensions"] = json!({"KHR_lights_punctual":{"light":0}});
        });
        assert!(crate::inspect_embedded_glb_with_scene_lights(&default_spot).is_ok());
        assert!(
            cache
                .prepare_static_embedded_textured_glb(
                    default_spot,
                    &ConvertLimits::default(),
                    &opts
                )
                .is_ok()
        );
        let null_spot = altered(|doc, _| {
            doc["extensionsUsed"] = json!(["KHR_lights_punctual"]);
            doc["extensions"] =
                json!({"KHR_lights_punctual":{"lights":[{"type":"spot","spot":null}]}});
            doc["nodes"][0]["extensions"] = json!({"KHR_lights_punctual":{"light":0}});
        });
        assert!(crate::inspect_embedded_glb_with_scene_lights(&null_spot).is_err());
    }

    #[test]
    fn textured_mode_preserves_png_uv_and_isolated_cache_identity() {
        let cache = PreparedModelCache::new(4, 16 * 1024 * 1024);
        let limits = ConvertLimits::default();
        let options = options();
        let source: Arc<[u8]> = Arc::from(TEXTURED);
        assert!(
            cache
                .prepare_static_embedded_glb(source.clone(), &limits, &options)
                .is_err()
        );
        assert_eq!(cache.retained().unwrap().0, 0);
        let first = cache
            .prepare_static_embedded_textured_glb(source.clone(), &limits, &options)
            .unwrap();
        assert!(!first.cache_hit);
        let conversion = &first.model.conversion;
        assert_eq!(conversion.asset_files.len(), 1);
        assert_eq!(conversion.texture_materials.len(), 1);
        assert_eq!(conversion.model.mesh_uvs.len(), 1);
        assert_eq!(
            conversion.texture_materials[0].asset,
            conversion.asset_files[0].id
        );
        assert!(
            conversion.asset_files[0]
                .png
                .starts_with(b"\x89PNG\r\n\x1a\n")
        );
        let hit = cache
            .prepare_static_embedded_textured_glb(source, &limits, &options)
            .unwrap();
        assert!(hit.cache_hit && Arc::ptr_eq(&first.model, &hit.model));
        // A model legal under both policies still needs distinct admission identities.
        let plain: Arc<[u8]> = Arc::from(UNTEXTURED);
        let strict = cache
            .prepare_static_embedded_glb(plain.clone(), &limits, &options)
            .unwrap();
        let broad = cache
            .prepare_static_embedded_textured_glb(plain.clone(), &limits, &options)
            .unwrap();
        assert!(!strict.cache_hit && !broad.cache_hit && !Arc::ptr_eq(&strict.model, &broad.model));
        assert!(
            cache
                .prepare_static_embedded_glb(plain.clone(), &limits, &options)
                .unwrap()
                .cache_hit
        );
        assert!(
            cache
                .prepare_static_embedded_textured_glb(plain, &limits, &options)
                .unwrap()
                .cache_hit
        );
        let pbr = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..options
        };
        let colored: Arc<[u8]> = Arc::from(TEXTURED);
        assert!(
            !cache
                .prepare_static_embedded_textured_glb(colored.clone(), &limits, &pbr)
                .unwrap()
                .cache_hit
        );
        assert!(
            cache
                .prepare_static_embedded_textured_glb(colored, &limits, &pbr)
                .unwrap()
                .cache_hit
        );
        assert!(cache.retained().unwrap().1 <= 16 * 1024 * 1024);
    }

    fn attach_normal_map(doc: &mut Value, binary: &mut Vec<u8>) {
        let offset = binary.len();
        for _ in 0..4 {
            for value in [1.0_f32, 0.0, 0.0, -1.0] {
                binary.extend(value.to_le_bytes());
            }
        }
        let view = doc["bufferViews"].as_array().unwrap().len();
        let accessor = doc["accessors"].as_array().unwrap().len();
        doc["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer": 0, "byteOffset": offset, "byteLength": 64, "target": 34962
        }));
        doc["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView": view, "componentType": 5126, "count": 4, "type": "VEC4"
        }));
        doc["meshes"][0]["primitives"][0]["attributes"]["TANGENT"] = json!(accessor);
        doc["materials"][0]["normalTexture"] = json!({"index": 0, "scale": -0.5});
    }

    #[test]
    fn normal_map_survives_expanded_and_linked_import_with_signed_tangents() {
        let source = altered(attach_normal_map);
        let opts = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..options()
        };
        let limits = ConvertLimits::default();
        let expanded =
            convert_gltf_with_options(&source, &limits, &mut |_| Err("external".into()), &opts)
                .unwrap();
        assert_eq!(expanded.texture_normal_maps.len(), 1);
        assert_eq!(
            expanded.texture_normal_maps[0].asset,
            expanded.texture_materials[0].asset
        );
        assert_eq!(expanded.model.materials[0].pbr.unwrap().normal_scale, -0.5);
        assert_eq!(
            expanded.model.mesh_uvs[0].tangents,
            vec![[1.0, 0.0, 0.0, -1.0]; 4]
        );
        let cache = PreparedModelCache::new(4, 16 * 1024 * 1024);
        let lease = cache
            .prepare_static_embedded_textured_glb(source, &limits, &opts)
            .unwrap();
        assert_eq!(
            lease.model.conversion.model.mesh_uvs[0].tangents,
            expanded.model.mesh_uvs[0].tangents
        );
        assert_eq!(
            lease.model.conversion.texture_normal_maps[0].asset,
            expanded.texture_normal_maps[0].asset
        );
        let mut linked = lease.into_owned().conversion;
        let rve_scene::Content::Scene3dTextured { textures, .. } =
            crate::placement::fitted_content(&mut linked, 320, 180, [0.0; 4]).unwrap()
        else {
            panic!("normal map must remain textured")
        };
        assert_eq!(textures.normal_maps.len(), 1);
        assert_eq!(textures.mesh_uvs[0].tangents[0][3], -1.0);
    }

    #[test]
    fn normal_mapped_skin_keeps_tangents_on_instance_specific_mesh() {
        let source = altered(|doc, binary| {
            attach_normal_map(doc, binary);
            let joints_offset = binary.len();
            binary.extend([0_u8; 16]);
            let weights_offset = binary.len();
            for _ in 0..4 {
                for value in [1.0_f32, 0.0, 0.0, 0.0] {
                    binary.extend(value.to_le_bytes());
                }
            }
            let view = doc["bufferViews"].as_array().unwrap().len();
            let accessor = doc["accessors"].as_array().unwrap().len();
            doc["bufferViews"].as_array_mut().unwrap().extend([
                json!({"buffer": 0, "byteOffset": joints_offset, "byteLength": 16}),
                json!({"buffer": 0, "byteOffset": weights_offset, "byteLength": 64}),
            ]);
            doc["accessors"].as_array_mut().unwrap().extend([
                json!({"bufferView": view, "componentType": 5121, "count": 4, "type": "VEC4"}),
                json!({"bufferView": view + 1, "componentType": 5126, "count": 4, "type": "VEC4"}),
            ]);
            doc["meshes"][0]["primitives"][0]["attributes"]["JOINTS_0"] = json!(accessor);
            doc["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"] = json!(accessor + 1);
            doc["nodes"][1]["skin"] = json!(0);
            doc["skins"] = json!([{"joints": [0]}]);
        });
        let opts = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..options()
        };
        let converted = convert_gltf_with_options(
            &source,
            &ConvertLimits::default(),
            &mut |_| Err("external".into()),
            &opts,
        )
        .unwrap();
        let object = &converted.model.objects[0];
        let mesh = converted
            .model
            .mesh_uvs
            .iter()
            .find(|uv| uv.mesh == object.mesh)
            .unwrap();
        assert_eq!(mesh.tangents, vec![[1.0, 0.0, 0.0, -1.0]; 4]);
        assert!(converted.model.meshes.iter().any(|m| m.id == object.mesh
            && matches!(
                m.source,
                rve_scene::scene3d::MeshSource3d::SkinnedIndexed { .. }
            )));
    }

    #[test]
    fn normal_map_generates_tangents_for_unambiguous_uvs() {
        let source = altered(|doc, _| {
            doc["materials"][0]["normalTexture"] = json!({"index": 0});
        });
        let opts = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..options()
        };
        let imported = convert_gltf_with_options(
            &source,
            &ConvertLimits::default(),
            &mut |_| Err("external".into()),
            &opts,
        )
        .unwrap();
        let tangents = &imported.model.mesh_uvs[0].tangents;
        assert_eq!(tangents.len(), 4);
        assert!(
            tangents
                .iter()
                .all(|v| v.iter().all(|x| x.is_finite()) && (v[3] == -1.0 || v[3] == 1.0))
        );
        let degenerate = altered(|doc, binary| {
            doc["materials"][0]["normalTexture"] = json!({"index": 0});
            binary[96..128].fill(0);
        });
        assert!(
            convert_gltf_with_options(
                &degenerate,
                &ConvertLimits::default(),
                &mut |_| Err("external".into()),
                &opts
            )
            .is_err()
        );
    }

    #[test]
    fn mirrored_uv_seam_splits_shared_vertices_and_preserves_skin_influences() {
        let source = altered(|doc, binary| {
            // Both triangles share vertices 0 and 2; the second UV triangle is mirrored.
            binary[120..124].copy_from_slice(&2.0_f32.to_le_bytes());
            binary[124..128].copy_from_slice(&1.0_f32.to_le_bytes());
            doc["materials"][0]["normalTexture"] = json!({"index": 0});
            let joints_offset = binary.len();
            binary.extend([0_u8, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
            let weights_offset = binary.len();
            for _ in 0..4 {
                for value in [1.0_f32, 0.0, 0.0, 0.0] {
                    binary.extend(value.to_le_bytes());
                }
            }
            let view = doc["bufferViews"].as_array().unwrap().len();
            let accessor = doc["accessors"].as_array().unwrap().len();
            doc["bufferViews"].as_array_mut().unwrap().extend([
                json!({"buffer":0,"byteOffset":joints_offset,"byteLength":16}),
                json!({"buffer":0,"byteOffset":weights_offset,"byteLength":64}),
            ]);
            doc["accessors"].as_array_mut().unwrap().extend([
                json!({"bufferView":view,"componentType":5121,"count":4,"type":"VEC4"}),
                json!({"bufferView":view+1,"componentType":5126,"count":4,"type":"VEC4"}),
            ]);
            doc["meshes"][0]["primitives"][0]["attributes"]["JOINTS_0"] = json!(accessor);
            doc["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"] = json!(accessor + 1);
            doc["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"second joint"}));
            doc["scenes"][0]["nodes"] = json!([0, 2]);
            doc["nodes"][1]["skin"] = json!(0);
            doc["skins"] = json!([{"joints":[0,2]}]);
        });
        let opts = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..options()
        };
        let limits = ConvertLimits::default();
        let convert = || {
            convert_gltf_with_options(&source, &limits, &mut |_| Err("external".into()), &opts)
                .unwrap()
        };
        let converted = convert();
        let object = &converted.model.objects[0];
        let mesh = converted
            .model
            .meshes
            .iter()
            .find(|mesh| mesh.id == object.mesh)
            .unwrap();
        let rve_scene::scene3d::MeshSource3d::SkinnedIndexed {
            vertices,
            triangles,
            skin,
        } = &mesh.source
        else {
            panic!("expected skinned indexed mesh")
        };
        let uv = converted
            .model
            .mesh_uvs
            .iter()
            .find(|binding| binding.mesh == object.mesh)
            .unwrap();
        assert_eq!(vertices.len(), 6);
        assert_eq!(uv.uv.len(), 6);
        assert_eq!(uv.tangents.len(), 6);
        assert_eq!(skin.influences.len(), 6);
        assert_eq!(triangles, &[[0, 1, 2], [4, 5, 3]]);
        for (duplicate, source) in [(4, 0), (5, 2)] {
            assert_eq!(vertices[duplicate], vertices[source]);
            assert_eq!(uv.uv[duplicate], uv.uv[source]);
            assert_eq!(skin.influences[duplicate], skin.influences[source]);
            assert_eq!(uv.tangents[duplicate][3], -uv.tangents[source][3]);
        }
        assert_ne!(skin.influences[0].joints[0], skin.influences[2].joints[0]);
        let repeated = convert();
        assert_eq!(repeated.model.meshes, converted.model.meshes);
        assert_eq!(repeated.model.mesh_uvs, converted.model.mesh_uvs);
        let static_source = altered(|doc, binary| {
            binary[120..124].copy_from_slice(&2.0_f32.to_le_bytes());
            binary[124..128].copy_from_slice(&1.0_f32.to_le_bytes());
            doc["materials"][0]["normalTexture"] = json!({"index": 0});
        });
        let static_converted = convert_gltf_with_options(
            &static_source,
            &limits,
            &mut |_| Err("external".into()),
            &opts,
        )
        .unwrap();
        let cache = PreparedModelCache::new(4, 16 * 1024 * 1024);
        let linked = cache
            .prepare_static_embedded_textured_glb(static_source, &limits, &opts)
            .unwrap();
        assert_eq!(
            linked.model.conversion.model.meshes,
            static_converted.model.meshes
        );
        assert_eq!(
            linked.model.conversion.model.mesh_uvs,
            static_converted.model.mesh_uvs
        );
        let mut too_small = limits;
        too_small.source.max_declared_vertices = 5;
        assert!(
            convert_gltf_with_options(&source, &too_small, &mut |_| Err("external".into()), &opts)
                .is_err()
        );
    }

    #[test]
    fn missing_normals_ignore_source_tangents_and_rebuild_flat_frames() {
        let source = altered(|doc, binary| {
            attach_normal_map(doc, binary);
            doc["meshes"][0]["primitives"][0]["attributes"]
                .as_object_mut()
                .unwrap()
                .remove("NORMAL");
            let tangent_offset = binary.len() - 64;
            for i in 0..4 {
                for (axis, value) in [0.0_f32, 0.0, 1.0, 1.0].into_iter().enumerate() {
                    let offset = tangent_offset + i * 16 + axis * 4;
                    binary[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
        });
        let opts = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..options()
        };
        let imported = convert_gltf_with_options(
            &source,
            &ConvertLimits::default(),
            &mut |_| Err("external".into()),
            &opts,
        )
        .unwrap();
        let uv = &imported.model.mesh_uvs[0];
        assert_eq!(uv.tangents.len(), 6);
        assert!(uv.tangents.iter().all(|t| t[2].abs() < 0.00001));
        assert_eq!(uv.uv.len(), 6);
    }

    #[test]
    fn packed_data_map_uses_scene_pbr_policy_and_capture_identity() {
        let cache = PreparedModelCache::new(4, 16 * 1024 * 1024);
        let source = altered(|doc, _| {
            doc["materials"][0]["pbrMetallicRoughness"]["metallicRoughnessTexture"] =
                json!({"index":0});
        });
        let limits = ConvertLimits::default();
        assert!(
            cache
                .prepare_static_embedded_textured_glb(source.clone(), &limits, &options())
                .is_err()
        );
        let pbr = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..options()
        };
        let prepared = cache
            .prepare_static_embedded_textured_glb(source.clone(), &limits, &pbr)
            .unwrap();
        let conversion = &prepared.model.conversion;
        assert_eq!(conversion.asset_files.len(), 1);
        assert_eq!(
            conversion.texture_materials[0].asset,
            conversion.texture_metallic_roughness[0].asset
        );
        assert!(
            cache
                .prepare_static_embedded_textured_glb(source, &limits, &pbr)
                .unwrap()
                .cache_hit
        );
        let data_only = altered(|doc, _| {
            let pbr = &mut doc["materials"][0]["pbrMetallicRoughness"];
            pbr.as_object_mut().unwrap().remove("baseColorTexture");
            pbr["metallicRoughnessTexture"] = json!({"index":0});
        });
        let lease = cache
            .prepare_static_embedded_textured_glb(data_only, &limits, &pbr)
            .unwrap();
        let mut conversion = lease.into_owned().conversion;
        assert!(conversion.texture_materials.is_empty());
        assert_eq!(conversion.texture_metallic_roughness.len(), 1);
        let content =
            crate::placement::fitted_content(&mut conversion, 320, 180, [0.0; 4]).unwrap();
        let rve_scene::Content::Scene3dTextured { textures, .. } = content else {
            panic!("data-only material must remain textured")
        };
        assert!(textures.materials.is_empty());
        assert_eq!(textures.metallic_roughness.len(), 1);
    }

    #[test]
    fn emissive_map_uses_pbr_policy_and_is_transferred_to_the_scene() {
        let cache = PreparedModelCache::new(4, 16 * 1024 * 1024);
        let source = altered(|doc, _| {
            doc["materials"][0]["pbrMetallicRoughness"]
                .as_object_mut()
                .unwrap()
                .remove("baseColorTexture");
            doc["materials"][0]["emissiveTexture"] = json!({"index":0});
            doc["materials"][0]["emissiveFactor"] = json!([0.3, 0.5, 0.7]);
        });
        let limits = ConvertLimits::default();
        assert!(
            cache
                .prepare_static_embedded_textured_glb(source.clone(), &limits, &options())
                .is_err()
        );
        let pbr = GltfImportOptions {
            metallic_roughness_pbr: true,
            ..options()
        };
        let first = cache
            .prepare_static_embedded_textured_glb(source.clone(), &limits, &pbr)
            .unwrap();
        let conversion = &first.model.conversion;
        assert_eq!(conversion.asset_files.len(), 1);
        assert_eq!(
            conversion.texture_emissive[0].asset,
            conversion.asset_files[0].id
        );
        assert_eq!(
            conversion.model.materials[0]
                .pbr
                .as_ref()
                .unwrap()
                .emissive_rgb,
            [0.3, 0.5, 0.7]
        );
        assert!(
            cache
                .prepare_static_embedded_textured_glb(source, &limits, &pbr)
                .unwrap()
                .cache_hit
        );
        let mut conversion = first.into_owned().conversion;
        let content =
            crate::placement::fitted_content(&mut conversion, 320, 180, [0.0; 4]).unwrap();
        let rve_scene::Content::Scene3dTextured { textures, .. } = content else {
            panic!("emissive-only material must remain textured")
        };
        assert_eq!(textures.emissive.len(), 1);
        assert!(textures.materials.is_empty() && textures.metallic_roughness.is_empty());
    }

    #[test]
    fn textured_mode_rejects_unsupported_sources_without_cache_mutation() {
        let cache = PreparedModelCache::new(4, 16 * 1024 * 1024);
        let limits = ConvertLimits::default();
        let options = options();
        let mut cases = vec![
            Arc::from(ANIMATED),
            altered(|doc, _| doc["samplers"][0]["wrapT"] = json!(10497)),
            altered(|doc, _| doc["samplers"][0]["magFilter"] = json!(9728)),
            altered(|doc, _| doc["materials"][0]["alphaMode"] = json!("BLEND")),
            altered(|doc, _| {
                doc["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["texCoord"] =
                    json!(1)
            }),
            altered(|doc, _| doc["images"][0]["uri"] = json!("outside.png")),
            altered(|doc, _| doc["skins"] = json!([{"joints":[0]}])),
            altered(|doc, _| {
                let unused = doc["images"][0].clone();
                doc["images"].as_array_mut().unwrap().push(unused);
            }),
            altered(|doc, bin| {
                // A valid RGBA PNG with alpha 128 must not be treated as opaque.
                let png = [
                    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0,
                    0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156,
                    99, 168, 48, 146, 107, 0, 0, 3, 55, 1, 73, 87, 195, 107, 93, 0, 0, 0, 0, 73,
                    69, 78, 68, 174, 66, 96, 130,
                ];
                let offset = bin.len();
                bin.extend(png);
                let views = doc["bufferViews"].as_array_mut().unwrap();
                let index = views.len();
                views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":png.len()}));
                doc["images"][0]["bufferView"] = json!(index);
            }),
        ];
        for source in cases.drain(..) {
            assert!(
                cache
                    .prepare_static_embedded_textured_glb(source, &limits, &options)
                    .is_err()
            );
            assert_eq!(cache.retained().unwrap(), (0, 0));
        }
        let mut tight = limits;
        tight.max_buffer_bytes = 1;
        assert!(
            cache
                .prepare_static_embedded_textured_glb(Arc::from(TEXTURED), &tight, &options)
                .is_err()
        );
        assert_eq!(cache.retained().unwrap(), (0, 0));
    }
}
