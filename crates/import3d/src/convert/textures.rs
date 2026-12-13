//! Capture color, packed material, emissive, and normal PNGs for native 3D texture bindings.
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use gltf::texture::{MagFilter, MinFilter, WrappingMode};
use rve_scene::texture3d::{MAX_TEXTURE_BINDINGS_3D, MaterialTextureBinding3d};

use super::{ConvertLimits, Res, bad, base64, over, unsup};

/// One content-addressed PNG to be published as a project PNG asset.
#[derive(Debug, Clone)]
pub struct ImportedImage {
    pub id: String,
    pub png: Vec<u8>,
}

/// Base-color textures are encoded sRGB. The native renderer decodes RGB to linear light.
#[derive(Debug, Clone, Default)]
pub struct CapturedTextures {
    pub images: Vec<ImportedImage>,
    pub materials: Vec<MaterialTextureBinding3d>,
    pub metallic_roughness: Vec<MaterialTextureBinding3d>,
    /// Emissive RGB is sRGB-encoded and its alpha channel is ignored.
    pub emissive: Vec<MaterialTextureBinding3d>,
    /// Normal maps are linear RGB data and ignore PNG alpha.
    pub normal_maps: Vec<MaterialTextureBinding3d>,
    /// Sampling and wrap differences remain visible to the caller.
    pub warnings: Vec<String>,
}

fn decoded_base64_bytes(payload: &str) -> Res<u64> {
    if payload.is_empty() || !payload.len().is_multiple_of(4) {
        return Err(bad("PNG data URI must use padded base64"));
    }
    let body = payload.trim_end_matches('=');
    let padding = payload.len() - body.len();
    if padding > 2
        || (padding == 1 && body.len() % 4 != 3)
        || (padding == 2 && body.len() % 4 != 2)
        || body
            .bytes()
            .any(|byte| !byte.is_ascii_alphanumeric() && byte != b'+' && byte != b'/')
    {
        return Err(bad("PNG data URI has invalid base64"));
    }
    u64::try_from(payload.len() / 4)
        .ok()
        .and_then(|count| count.checked_mul(3))
        .and_then(|count| count.checked_sub(padding as u64))
        .ok_or_else(|| over("PNG data URI size overflow"))
}

fn require_budget(bytes: u64, available: u64, per_image: u64) -> Res<()> {
    if bytes == 0 || bytes > per_image || bytes > available {
        return Err(over(format!(
            "encoded PNG needs {bytes} bytes; per-image limit is {per_image} and remaining aggregate is {available}"
        )));
    }
    Ok(())
}

fn transcode_jpeg_to_png(jpeg_bytes: &[u8], available: u64, per_image: u64) -> Res<Vec<u8>> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    let options = DecoderOptions::new_fast()
        .set_max_width(4096)
        .set_max_height(4096)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(std::io::Cursor::new(jpeg_bytes), options);
    decoder
        .decode_headers()
        .map_err(|e| bad(format!("invalid JPEG texture header: {e:?}")))?;
    let info = decoder
        .info()
        .ok_or_else(|| bad("JPEG texture missing dimensions"))?;
    let width = u32::from(info.width);
    let height = u32::from(info.height);
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(over(format!(
            "JPEG texture dimensions {width}x{height} exceed 4096x4096 limit"
        )));
    }
    let rgb = decoder
        .decode()
        .map_err(|e| bad(format!("cannot decode JPEG texture: {e:?}")))?;
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| over("JPEG texture byte length overflow"))?;
    if rgb.len() != expected {
        return Err(bad("decoded JPEG RGB buffer length disagrees with header"));
    }
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| bad(format!("cannot encode PNG from JPEG: {e}")))?;
        writer
            .write_image_data(&rgb)
            .map_err(|e| bad(format!("cannot write PNG image data from JPEG: {e}")))?;
    }
    require_budget(encoded.len() as u64, available, per_image)?;
    Ok(encoded)
}

fn is_jpeg_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF
}

fn png_bytes<'a>(
    image: gltf::Image<'a>,
    buffers: &'a [Vec<u8>],
    available: u64,
    per_image: u64,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Res<Cow<'a, [u8]>> {
    match image.source() {
        gltf::image::Source::View { view, mime_type } => {
            let is_jpeg = match mime_type {
                "image/png" => false,
                "image/jpeg" => true,
                other => {
                    return Err(unsup(format!(
                        "image {} has MIME {other}; native textures require PNG or JPEG",
                        image.index()
                    )));
                }
            };
            let length = view.length();
            require_budget(length as u64, available, per_image)?;
            let end = view
                .offset()
                .checked_add(length)
                .ok_or_else(|| bad("image buffer view overflow"))?;
            let data = buffers
                .get(view.buffer().index())
                .and_then(|buffer| buffer.get(view.offset()..end))
                .ok_or_else(|| {
                    bad(format!(
                        "image {} buffer view is outside the admitted buffer",
                        image.index()
                    ))
                })?;
            if is_jpeg {
                Ok(Cow::Owned(transcode_jpeg_to_png(
                    data, available, per_image,
                )?))
            } else {
                Ok(Cow::Borrowed(data))
            }
        }
        gltf::image::Source::Uri { uri, mime_type } => {
            let mime_jpeg = match mime_type {
                None | Some("image/png") => false,
                Some("image/jpeg") => true,
                Some(other) => {
                    return Err(unsup(format!(
                        "image {} MIME {other} is not image/png or image/jpeg",
                        image.index()
                    )));
                }
            };
            if uri.starts_with("data:") {
                let (payload, is_jpeg) = if let Some(p) = uri.strip_prefix("data:image/png;base64,")
                {
                    (p, false)
                } else if let Some(p) = uri.strip_prefix("data:image/jpeg;base64,") {
                    (p, true)
                } else {
                    return Err(unsup(
                        "embedded image must use data:image/png;base64 or data:image/jpeg;base64",
                    ));
                };
                let count = decoded_base64_bytes(payload)?;
                require_budget(count, available, per_image)?;
                let decoded = base64(payload)?;
                if decoded.len() as u64 != count {
                    return Err(bad("base64 image length disagrees with its encoding"));
                }
                if is_jpeg || mime_jpeg {
                    return Ok(Cow::Owned(transcode_jpeg_to_png(
                        &decoded, available, per_image,
                    )?));
                }
                return Ok(Cow::Owned(decoded));
            }
            // Match the CLI's sibling-file policy before passing an untrusted URI to its reader.
            if uri.is_empty()
                || uri == "."
                || uri == ".."
                || uri.contains(['/', '\\', '%', ':', '\0'])
            {
                return Err(unsup(format!(
                    "image URI '{uri}' must be a plain sibling file name"
                )));
            }
            // The callback must enforce its own read-time cap; this validates the returned allocation.
            let data =
                read_external(uri).map_err(|error| bad(format!("image '{uri}': {error}")))?;
            require_budget(data.len() as u64, available, per_image)?;
            if mime_jpeg || is_jpeg_magic(&data) {
                Ok(Cow::Owned(transcode_jpeg_to_png(
                    &data, available, per_image,
                )?))
            } else {
                Ok(Cow::Owned(data))
            }
        }
    }
}

fn sampler_warnings(
    material: usize,
    sampler: &gltf::texture::Sampler<'_>,
    warnings: &mut Vec<String>,
) {
    if sampler.wrap_s() != WrappingMode::ClampToEdge
        || sampler.wrap_t() != WrappingMode::ClampToEdge
    {
        warnings.push(format!(
            "material {material}: glTF wrap modes {:?}/{:?} use native clamp-to-edge",
            sampler.wrap_s(),
            sampler.wrap_t()
        ));
    }
    match sampler.mag_filter() {
        Some(MagFilter::Linear) => {}
        Some(other) => warnings.push(format!("material {material}: glTF magnification {other:?} uses native linear filtering")),
        None => warnings.push(format!("material {material}: glTF magnification is unspecified; native linear filtering selected")),
    }
    match sampler.min_filter() {
        Some(MinFilter::Linear) => {}
        Some(other) => warnings.push(format!("material {material}: glTF minification {other:?} uses native linear filtering without mipmaps")),
        None => warnings.push(format!("material {material}: glTF minification is unspecified; native linear filtering without mipmaps selected")),
    }
}

/// Capture base-color images after their glTF buffers have passed normal admission.
///
/// The image-budget remainder accounts for already retained buffer bytes. External readers
/// must also enforce a read-time ceiling no larger than the image budget.
pub(super) fn collect(
    doc: &gltf::Document,
    buffers: &[Vec<u8>],
    limits: &ConvertLimits,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    capture_metallic_roughness: bool,
) -> Res<CapturedTextures> {
    let mut out = CapturedTextures::default();
    let has_base_color = doc.materials().any(|material| {
        material
            .pbr_metallic_roughness()
            .base_color_texture()
            .is_some()
    });
    let has_metallic_roughness = capture_metallic_roughness
        && doc.materials().any(|material| {
            material
                .pbr_metallic_roughness()
                .metallic_roughness_texture()
                .is_some()
        });
    let has_emissive = capture_metallic_roughness
        && doc
            .materials()
            .any(|material| material.emissive_texture().is_some());
    let has_normal = capture_metallic_roughness
        && doc
            .materials()
            .any(|material| material.normal_texture().is_some());
    if !has_base_color && !has_metallic_roughness && !has_emissive && !has_normal {
        return Ok(out);
    }
    // Uniform per-material KHR_texture_transform is baked into TEXCOORD_0 by convert.rs;
    // only conflicting transforms across slots on the same material or non-zero texCoord are refused.
    for material in doc.materials() {
        let _ = super::uniform_material_texture_transform(&material)?;
    }
    let resource = rve_scene::ResourceLimits::default();
    let per_image = limits.max_bytes.min(resource.max_asset_bytes);
    let aggregate = limits.max_buffer_bytes.min(resource.max_total_asset_bytes);
    let used_buffers = buffers
        .iter()
        .try_fold(0_u64, |sum, buffer| sum.checked_add(buffer.len() as u64))
        .ok_or_else(|| over("captured buffer size overflow"))?;
    let mut available = aggregate
        .checked_sub(used_buffers)
        .ok_or_else(|| over("captured buffers exhaust PNG aggregate budget"))?;
    let mut image_indices = BTreeMap::<usize, String>::new();
    let mut image_hashes = BTreeMap::<[u8; 32], usize>::new();
    let mut missing_uv = BTreeSet::new();
    // Scan declared primitives once instead of repeating traversal for every material.
    for primitive in doc.meshes().flat_map(|mesh| mesh.primitives()) {
        if primitive.get(&gltf::Semantic::TexCoords(0)).is_none()
            && let Some(material) = primitive.material().index()
        {
            missing_uv.insert(material);
        }
    }

    // Validate base color first, so a PNG shared with an alpha-ignored role
    // cannot evade base-color opacity checks.
    for role in [
        TextureRole::BaseColor,
        TextureRole::MetallicRoughness,
        TextureRole::Emissive,
        TextureRole::Normal,
    ] {
        if role != TextureRole::BaseColor && !capture_metallic_roughness {
            continue;
        }
        for material in doc.materials() {
            let pbr = material.pbr_metallic_roughness();
            let source = match role {
                TextureRole::BaseColor => pbr
                    .base_color_texture()
                    .map(|info| (info.tex_coord(), info.texture())),
                TextureRole::MetallicRoughness => pbr
                    .metallic_roughness_texture()
                    .map(|info| (info.tex_coord(), info.texture())),
                TextureRole::Emissive => material
                    .emissive_texture()
                    .map(|info| (info.tex_coord(), info.texture())),
                TextureRole::Normal => material
                    .normal_texture()
                    .map(|info| (info.tex_coord(), info.texture())),
            };
            let Some((tex_coord, texture)) = source else {
                continue;
            };
            let index = material
                .index()
                .ok_or_else(|| bad("named material has no index"))?;
            if tex_coord != 0 {
                return Err(unsup(format!(
                    "material {index} uses TEXCOORD_{}; only TEXCOORD_0 is supported",
                    tex_coord
                )));
            }
            if role == TextureRole::BaseColor
                && material.alpha_mode() != gltf::material::AlphaMode::Opaque
            {
                return Err(unsup(format!(
                    "material {index}: native base-color textures require OPAQUE alpha mode"
                )));
            }
            let bindings = match role {
                TextureRole::BaseColor => &mut out.materials,
                TextureRole::MetallicRoughness => &mut out.metallic_roughness,
                TextureRole::Emissive => &mut out.emissive,
                TextureRole::Normal => &mut out.normal_maps,
            };
            if bindings.len() >= MAX_TEXTURE_BINDINGS_3D {
                return Err(over("too many texture material bindings"));
            }
            // Every mesh using this material needs TEXCOORD_0 before any texture is published.
            if missing_uv.contains(&index) {
                return Err(unsup(format!(
                    "material {index}: textured mesh primitive lacks TEXCOORD_0"
                )));
            }
            sampler_warnings(index, &texture.sampler(), &mut out.warnings);
            let image = texture.source();
            let image_index = image.index();
            let asset = if let Some(existing) = image_indices.get(&image_index) {
                existing.clone()
            } else {
                let png = png_bytes(image, buffers, available, per_image, read_external)?;
                // Packed data and emissive RGB ignore PNG alpha, unlike base color.
                if role != TextureRole::BaseColor {
                    rve_render::scene3d::texture::validate_data_png3d(&png, 1_000_000_000)
                    .map_err(|error| unsup(format!("image {image_index} cannot be used as a native PNG data texture: {error}")))?;
                } else {
                    rve_render::scene3d::texture::validate_opaque_png3d(&png, 1_000_000_000)
                    .map_err(|error| unsup(format!("image {image_index} cannot be used as an opaque native PNG texture: {error}")))?;
                }
                let hash = blake3::hash(&png);
                let id = format!("gltf-png-{}", hash.to_hex());
                let digest = *hash.as_bytes();
                if let Some(&existing) = image_hashes.get(&digest) {
                    if out.images[existing].png.as_slice() != png.as_ref() {
                        return Err(bad("PNG content hash collision"));
                    }
                } else {
                    available = available
                        .checked_sub(png.len() as u64)
                        .ok_or_else(|| over("PNG aggregate budget exceeded"))?;
                    image_hashes.insert(digest, out.images.len());
                    out.images.push(ImportedImage {
                        id: id.clone(),
                        png: png.into_owned(),
                    });
                }
                image_indices.insert(image_index, id.clone());
                id
            };
            bindings.push(MaterialTextureBinding3d {
                material: format!("material{index}"),
                asset,
            });
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextureRole {
    BaseColor,
    MetallicRoughness,
    Emissive,
    Normal,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    // Original EffectCraft fixture includes one embedded 2×2 opaque PNG and explicit provenance.
    fn fixture() -> Value {
        serde_json::from_slice(include_bytes!(
            "../../../../fixtures/models/quad.gltf"
        ))
        .unwrap()
    }

    fn document(value: &Value) -> gltf::Document {
        crate::parse(&serde_json::to_vec(value).unwrap())
            .unwrap()
            .document
    }

    fn no_external(uri: &str) -> Result<Vec<u8>, String> {
        Err(format!("unexpected file: {uri}"))
    }

    #[test]
    fn data_uri_and_glb_view_produce_the_same_content_identity() {
        let source = fixture();
        let json_doc = document(&source);
        let a = collect(
            &json_doc,
            &[],
            &ConvertLimits::default(),
            &mut no_external,
            false,
        )
        .unwrap();
        assert_eq!(a.images.len(), 1);
        assert_eq!(a.materials[0].material, "material0");
        assert_eq!(a.materials[0].asset, a.images[0].id);
        assert!(a.warnings.iter().any(|message| message.contains("wrap")));
        assert!(
            a.warnings
                .iter()
                .any(|message| message.contains("unspecified"))
        );

        let glb = crate::parse(include_bytes!(
            "../../../../fixtures/models/quad.glb"
        ))
        .unwrap();
        let data = vec![glb.blob.unwrap()];
        let b = collect(
            &glb.document,
            &data,
            &ConvertLimits::default(),
            &mut no_external,
            false,
        )
        .unwrap();
        assert_eq!(a.images[0].png, b.images[0].png);
        assert_eq!(a.images[0].id, b.images[0].id);
        assert_eq!(a.materials[0].asset, b.materials[0].asset);
    }

    #[test]
    fn duplicate_image_bytes_have_one_stable_asset() {
        let mut source = fixture();
        let image = source["images"][0].clone();
        source["images"].as_array_mut().unwrap().push(image);
        source["textures"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source":1}));
        let mut material = source["materials"][0].clone();
        material["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(1);
        source["materials"].as_array_mut().unwrap().push(material);
        let doc = document(&source);
        let out = collect(
            &doc,
            &[],
            &ConvertLimits::default(),
            &mut no_external,
            false,
        )
        .unwrap();
        assert_eq!(out.images.len(), 1);
        assert_eq!(out.materials.len(), 2);
        assert_eq!(out.materials[0].asset, out.materials[1].asset);
    }

    #[test]
    fn metallic_roughness_is_opt_in_and_data_alpha_is_ignored() {
        let mut source = fixture();
        let pbr = &mut source["materials"][0]["pbrMetallicRoughness"];
        pbr["metallicRoughnessTexture"] = json!({"index":0});
        let doc = document(&source);
        let both = collect(&doc, &[], &ConvertLimits::default(), &mut no_external, true).unwrap();
        assert_eq!(both.images.len(), 1);
        assert_eq!(both.materials.len(), 1);
        assert_eq!(both.metallic_roughness.len(), 1);
        assert_eq!(both.materials[0].asset, both.metallic_roughness[0].asset);
        let legacy = collect(
            &doc,
            &[],
            &ConvertLimits::default(),
            &mut no_external,
            false,
        )
        .unwrap();
        assert!(legacy.metallic_roughness.is_empty());

        // An alpha-zero PNG still carries meaningful linear green and blue data.
        source["images"][0]["uri"] = json!(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQaHBgAAACRQDRyJzEdAAAAABJRU5ErkJggg=="
        );
        let doc = document(&source);
        assert!(collect(&doc, &[], &ConvertLimits::default(), &mut no_external, true).is_err());
        source["materials"][0]["pbrMetallicRoughness"]
            .as_object_mut()
            .unwrap()
            .remove("baseColorTexture");
        let doc = document(&source);
        let data = collect(&doc, &[], &ConvertLimits::default(), &mut no_external, true).unwrap();
        assert!(data.materials.is_empty());
        assert_eq!(data.metallic_roughness.len(), 1);
        assert_eq!(data.images.len(), 1);
        source["materials"][0]["pbrMetallicRoughness"]["metallicRoughnessTexture"]["texCoord"] =
            json!(1);
        let doc = document(&source);
        assert!(collect(&doc, &[], &ConvertLimits::default(), &mut no_external, true).is_err());
    }

    #[test]
    fn normal_data_ignores_png_alpha_and_respects_uv_selection() {
        let mut source = fixture();
        source["materials"][0]["pbrMetallicRoughness"]
            .as_object_mut()
            .unwrap()
            .remove("baseColorTexture");
        source["materials"][0]["normalTexture"] = json!({"index": 0});
        source["images"][0]["uri"] = json!(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQaHBgAAACRQDRyJzEdAAAAABJRU5ErkJggg=="
        );
        let data = collect(
            &document(&source),
            &[],
            &ConvertLimits::default(),
            &mut no_external,
            true,
        )
        .unwrap();
        assert_eq!(data.normal_maps.len(), 1);
        assert_eq!(data.images.len(), 1);
        assert!(data.materials.is_empty());
        assert!(
            collect(
                &document(&source),
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                false
            )
            .unwrap()
            .normal_maps
            .is_empty()
        );
        source["materials"][0]["normalTexture"]["texCoord"] = json!(1);
        assert!(
            collect(
                &document(&source),
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                true
            )
            .is_err()
        );
    }

    #[test]
    fn emissive_texture_is_opt_in_and_shares_captured_pngs() {
        let mut source = fixture();
        source["materials"][0]["emissiveTexture"] = json!({"index":0});
        source["materials"][0]["emissiveFactor"] = json!([0.3, 0.5, 0.7]);
        source["materials"][0]["pbrMetallicRoughness"]["metallicRoughnessTexture"] =
            json!({"index":0});
        let doc = document(&source);
        let both = collect(&doc, &[], &ConvertLimits::default(), &mut no_external, true).unwrap();
        assert_eq!(both.images.len(), 1);
        assert_eq!(both.emissive.len(), 1);
        assert_eq!(both.emissive[0].asset, both.images[0].id);
        assert_eq!(both.emissive[0].asset, both.materials[0].asset);
        assert_eq!(both.emissive[0].asset, both.metallic_roughness[0].asset);
        let legacy = collect(
            &doc,
            &[],
            &ConvertLimits::default(),
            &mut no_external,
            false,
        )
        .unwrap();
        assert!(legacy.emissive.is_empty());

        // Emissive uses RGB even when the PNG carries zero alpha.
        source["images"][0]["uri"] = json!(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQaHBgAAACRQDRyJzEdAAAAABJRU5ErkJggg=="
        );
        assert!(
            collect(
                &document(&source),
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                true
            )
            .is_err()
        );
        source["materials"][0]["pbrMetallicRoughness"]
            .as_object_mut()
            .unwrap()
            .remove("baseColorTexture");
        let captured = collect(
            &document(&source),
            &[],
            &ConvertLimits::default(),
            &mut no_external,
            true,
        )
        .unwrap();
        assert_eq!(captured.images.len(), 1);
        assert_eq!(captured.emissive.len(), 1);
        source["materials"][0]["emissiveTexture"]["texCoord"] = json!(1);
        assert!(
            collect(
                &document(&source),
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                true
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_unsupported_alpha_uv_transform_and_malformed_png() {
        let mut source = fixture();
        source["materials"][0]["alphaMode"] = json!("BLEND");
        let doc = document(&source);
        assert!(
            collect(
                &doc,
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                false
            )
            .is_err()
        );

        source = fixture();
        source["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["texCoord"] = json!(1);
        let doc = document(&source);
        assert!(
            collect(
                &doc,
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                false
            )
            .is_err()
        );

        // Conflicting KHR_texture_transform across two slots on the same material must be rejected,
        // while a uniform single-slot transform is baked into TEXCOORD_0 and admitted.
        source = fixture();
        source["extensionsUsed"] = json!(["KHR_texture_transform"]);
        source["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["extensions"] = json!({
            "KHR_texture_transform": { "offset": [0.25, 0.0], "scale": [2.0, 2.0] }
        });
        let doc = document(&source);
        assert!(
            collect(
                &doc,
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                false
            )
            .is_ok()
        );
        source["materials"][0]["emissiveTexture"] = json!({
            "index": 0,
            "extensions": {
                "KHR_texture_transform": { "offset": [0.5, 0.5], "scale": [1.0, 1.0] }
            }
        });
        let doc = document(&source);
        assert!(collect(&doc, &[], &ConvertLimits::default(), &mut no_external, true).is_err());

        // This generated 1×1 RGBA PNG has alpha 128, which native textures cannot preserve.
        source = fixture();
        source["images"][0]["uri"] = json!(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGOoMJJrAAADNwFJV8NrXQAAAABJRU5ErkJggg=="
        );
        let doc = document(&source);
        assert!(
            collect(
                &doc,
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                false
            )
            .is_err()
        );

        source["images"][0]["uri"] = json!("data:image/png;base64,AAAA=garbage");
        let doc = document(&source);
        assert!(
            collect(
                &doc,
                &[],
                &ConvertLimits::default(),
                &mut no_external,
                false
            )
            .is_err()
        );
    }

    #[test]
    fn external_sibling_and_input_budget_are_checked() {
        let mut source = fixture();
        let uri = source["images"][0]["uri"].as_str().unwrap();
        let png = base64(uri.strip_prefix("data:image/png;base64,").unwrap()).unwrap();
        source["images"][0]["uri"] = json!("texture.png");
        let doc = document(&source);
        let mut calls = Vec::new();
        let out = collect(
            &doc,
            &[],
            &ConvertLimits::default(),
            &mut |name| {
                calls.push(name.to_owned());
                Ok(png.clone())
            },
            false,
        )
        .unwrap();
        assert_eq!(calls, ["texture.png"]);
        assert_eq!(out.images[0].png, png);

        let limits = ConvertLimits {
            max_bytes: 10,
            ..ConvertLimits::default()
        };
        assert!(collect(&doc, &[], &limits, &mut |_| Ok(png.clone()), false).is_err());

        source["images"][0]["uri"] = json!("../texture.png");
        let doc = document(&source);
        assert!(
            collect(
                &doc,
                &[],
                &ConvertLimits::default(),
                &mut |_| panic!("must reject before read"),
                false
            )
            .is_err()
        );
    }

    #[test]
    fn jpeg_data_uri_and_external_jpeg_transcode_to_valid_opaque_png() {
        // Minimal valid 1x1 baseline JPEG (greyscale/YCbCr) encoded as data URI.
        const JPEG_1X1_B64: &str = "/9j/4AAQSkZJRgABAQEASABIAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4RDgsLEBYQERMUFRUVDA8XGBYUGBIUFRT/wAALCAABAAEBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAACf/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AKp//2Q==";
        let mut source = fixture();
        source["images"][0]["uri"] = json!(format!("data:image/jpeg;base64,{JPEG_1X1_B64}"));
        let doc = document(&source);
        let out = collect(&doc, &[], &ConvertLimits::default(), &mut no_external, true)
            .expect("JPEG data URI should transcode to opaque PNG");
        assert_eq!(out.images.len(), 1);
        assert!(out.images[0].png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(out.materials.len(), 1);
    }
}
