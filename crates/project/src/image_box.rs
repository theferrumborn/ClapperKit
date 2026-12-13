//! Static image placement and clipping using immutable captured sources.
use crate::{Project, ProjectError, text_box::TextBoxAlign, validate};
use rve_scene::{AssetKind, Content, Mask, Scene, Transform};

/// Object-fit behavior for a static image in its owner-local viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFit {
    Contain,
    Cover,
    Fill,
    None,
    ScaleDown,
}

pub struct PreparedImageBox {
    pub scene: Scene,
    pub source_size: [u32; 2],
    pub fitted_rectangle: [f64; 4],
    pub source_blake3: String,
}

pub struct PreparedSvgImageBox {
    pub scene: Scene,
    pub source_viewport: [f64; 2],
    pub fitted_rectangle: [f64; 4],
    pub source_blake3: String,
}

/// Contain one static image in its owner's local box without cropping or stretching.
pub fn prepare_static_image_box_for_owner(
    project: &Project,
    composition: Option<&str>,
    layer_id: &str,
    rectangle: [f64; 4],
    alignment: [TextBoxAlign; 2],
) -> Result<PreparedImageBox, ProjectError> {
    prepare_static_image_box_for_owner_with_fit(
        project,
        composition,
        layer_id,
        rectangle,
        alignment,
        ImageFit::Contain,
    )
}

/// Fit and, when required, clip a static PNG or indexed PNG to its box.
pub fn prepare_static_image_box_for_owner_with_fit(
    project: &Project,
    composition: Option<&str>,
    layer_id: &str,
    rectangle: [f64; 4],
    alignment: [TextBoxAlign; 2],
    fit: ImageFit,
) -> Result<PreparedImageBox, ProjectError> {
    let prepared = prepare_image_box(
        project,
        composition,
        layer_id,
        rectangle,
        alignment,
        AssetKind::Png,
        fit,
    )?;
    Ok(PreparedImageBox {
        scene: prepared.scene,
        source_size: prepared.source_viewport.map(|value| value as u32),
        fitted_rectangle: prepared.fitted_rectangle,
        source_blake3: prepared.source_blake3,
    })
}

/// Contain a static SVG using the root viewport resolved by its admitted parser.
pub fn prepare_static_svg_box_for_owner(
    project: &Project,
    composition: Option<&str>,
    layer_id: &str,
    rectangle: [f64; 4],
    alignment: [TextBoxAlign; 2],
) -> Result<PreparedSvgImageBox, ProjectError> {
    prepare_static_svg_box_for_owner_with_fit(
        project,
        composition,
        layer_id,
        rectangle,
        alignment,
        ImageFit::Contain,
    )
}

/// Fit and, when required, clip a static SVG viewport to its box.
pub fn prepare_static_svg_box_for_owner_with_fit(
    project: &Project,
    composition: Option<&str>,
    layer_id: &str,
    rectangle: [f64; 4],
    alignment: [TextBoxAlign; 2],
    fit: ImageFit,
) -> Result<PreparedSvgImageBox, ProjectError> {
    prepare_image_box(
        project,
        composition,
        layer_id,
        rectangle,
        alignment,
        AssetKind::Svg,
        fit,
    )
}

fn prepare_image_box(
    project: &Project,
    composition: Option<&str>,
    layer_id: &str,
    rectangle: [f64; 4],
    alignment: [TextBoxAlign; 2],
    kind: AssetKind,
    fit: ImageFit,
) -> Result<PreparedSvgImageBox, ProjectError> {
    let invalid = |message: &str| ProjectError::Invalid(message.into());
    let owner = match composition {
        Some(id) => project
            .scene
            .composition(id)
            .ok_or_else(|| invalid("image box composition not found"))?,
        None => project.scene.visual(),
    };
    let [x, y, width, height] = rectangle;
    if !rectangle.into_iter().all(f64::is_finite)
        || x < 0.0
        || y < 0.0
        || width <= 0.0
        || height <= 0.0
        || x + width > f64::from(owner.width)
        || y + height > f64::from(owner.height)
    {
        return Err(invalid(
            "image box must be finite, positive and inside its owning canvas",
        ));
    }
    if project.scene.authoring.is_some() || !project.scene.authoring_instances.is_empty() {
        return Err(invalid(
            "image box requires a scene without recipe ownership; detach ownership first",
        ));
    }
    if owner.camera.is_some() {
        return Err(invalid("image box requires an unprojected owning canvas"));
    }
    let layer = owner
        .layers
        .iter()
        .find(|layer| layer.id == layer_id)
        .ok_or_else(|| invalid("image layer not found in selected owner"))?;
    // The local rectangle cannot bound animated or effect-expanded paint.
    if !layer.animations.is_empty()
        || layer.transform.scale_x != 1.0
        || layer.transform.scale_y != 1.0
        || layer.transform.rotation_degrees != 0.0
        || layer.mask.is_some()
        || !layer.effects.is_empty()
        || layer.timeline.is_some()
        || layer.motion_path.is_some()
        || layer.depth.is_some()
        || layer.text_motion.is_some()
        || layer.rig_attachment.is_some()
        || layer.rig_playback.is_some()
        || layer.backdrop.is_some()
        || layer.geometry.is_some()
        || layer.sampling.is_some()
        || layer.audio_driver.is_some()
    {
        return Err(invalid(
            "image box requires static, unscaled image content without paint modifiers",
        ));
    }
    let (asset, indexed) = match (&layer.content, kind) {
        // Re-fitting an existing crop as a full image would discard its source sampling window.
        (Content::ImageRegion { .. }, _) => {
            return Err(invalid(
                "image box cannot re-fit an existing image source region",
            ));
        }
        (Content::Image { asset, .. }, AssetKind::Png)
        | (Content::Svg { asset, .. }, AssetKind::Svg) => (asset, false),
        (Content::IndexedImage { asset, .. }, AssetKind::Png) => (asset, true),
        (_, AssetKind::Clip) => {
            return Err(invalid(
                "static image boxes cannot prepare video-clip sources",
            ));
        }
        _ => {
            return Err(invalid(
                "image box content does not match the requested preparation",
            ));
        }
    };
    if !project
        .scene
        .assets
        .iter()
        .any(|source| source.id == *asset && source.kind == kind)
    {
        return Err(invalid(
            "image box source kind does not match the requested preparation",
        ));
    }
    let bytes = project
        .render_inputs
        .asset_bytes
        .get(asset)
        .ok_or_else(|| invalid("captured image source is missing"))?;
    // Validate captured bytes with the renderer's parsers. A tiny admitted SVG
    // output supplies its intrinsic viewport without allocating raster pixels.
    let source_viewport = match kind {
        AssetKind::Clip | AssetKind::Hdr | AssetKind::Glb => {
            return Err(invalid("static image boxes require PNG or SVG sources"));
        }
        AssetKind::Png if indexed => {
            // Preserve indexed pixels and palette semantics by validating the same decoder as rendering.
            let source = rve_graphics::decode_indexed_png(bytes, &Default::default())
                .map_err(|error| ProjectError::Invalid(error.to_string()))?;
            if let Content::IndexedImage { palette, .. } = &layer.content {
                // The renderer requires every source index and embedded cycle to fit its palette.
                match palette {
                    rve_scene::IndexedPalette::Embedded { cycle: Some(cycle) }
                        if !cycle
                            .validation_errors(source.palette.len(), "indexed_image.palette.cycle")
                            .is_empty() =>
                    {
                        return Err(invalid("indexed image cycle exceeds source palette"));
                    }
                    rve_scene::IndexedPalette::Override { palette }
                        if usize::from(source.max_index) >= palette.colors.len() =>
                    {
                        return Err(invalid("indexed image exceeds override palette length"));
                    }
                    _ => {}
                }
            }
            [f64::from(source.width), f64::from(source.height)]
        }
        AssetKind::Png => {
            let source = rve_graphics::rasterize_png(bytes, &Default::default())
                .map_err(|error| ProjectError::Invalid(error.to_string()))?;
            [f64::from(source.width), f64::from(source.height)]
        }
        AssetKind::Svg => rve_graphics::prepare_svg_raster(bytes, 1, 1, &Default::default())
            .map_err(|error| ProjectError::Invalid(error.to_string()))?
            .source_viewport_size(),
    };
    let contain_scale = (width / source_viewport[0]).min(height / source_viewport[1]);
    let scale = match fit {
        ImageFit::Contain => contain_scale,
        ImageFit::Cover => (width / source_viewport[0]).max(height / source_viewport[1]),
        ImageFit::None => 1.0,
        ImageFit::ScaleDown => contain_scale.min(1.0),
        ImageFit::Fill => 1.0,
    };
    let (fitted_width, fitted_height) = match fit {
        ImageFit::Fill => (width, height),
        ImageFit::Contain | ImageFit::ScaleDown => (
            (source_viewport[0] * scale).min(width),
            (source_viewport[1] * scale).min(height),
        ),
        ImageFit::Cover | ImageFit::None => {
            (source_viewport[0] * scale, source_viewport[1] * scale)
        }
    };
    if !fitted_width.is_finite()
        || !fitted_height.is_finite()
        || fitted_width <= 0.0
        || fitted_height <= 0.0
    {
        return Err(invalid("image box fit produced invalid dimensions"));
    }
    let offset = |space: f64, align: TextBoxAlign| {
        space
            * match align {
                TextBoxAlign::Start => 0.0,
                TextBoxAlign::Center => 0.5,
                TextBoxAlign::End => 1.0,
            }
    };
    let fitted_rectangle = [
        x + offset(width - fitted_width, alignment[0]),
        y + offset(height - fitted_height, alignment[1]),
        fitted_width,
        fitted_height,
    ];
    let mut scene = project.scene.clone();
    let layers = match composition {
        Some(id) => {
            &mut scene
                .compositions
                .iter_mut()
                .find(|owner| owner.id == id)
                .ok_or_else(|| invalid("image box composition not found"))?
                .layers
        }
        None => &mut scene.layers,
    };
    let layer = layers
        .iter_mut()
        .find(|layer| layer.id == layer_id)
        .ok_or_else(|| invalid("image layer not found"))?;
    layer.transform.x = fitted_rectangle[0];
    layer.transform.y = fitted_rectangle[1];
    // Edit dimensions in place so indexed palette bindings and cycles survive placement.
    match &mut layer.content {
        Content::Image { width, height, .. }
        | Content::IndexedImage { width, height, .. }
        | Content::Svg { width, height, .. } => {
            *width = fitted_width;
            *height = fitted_height;
        }
        _ => return Err(invalid("image box content changed during preparation")),
    }
    if fitted_width > width || fitted_height > height {
        // Static layers have no existing mask; crop in the owning canvas coordinates.
        layer.mask = Some(Mask {
            content: Content::Rect {
                width,
                height,
                radius: 0.0,
            },
            transform: Transform {
                x,
                y,
                ..Transform::default()
            },
            animations: Vec::new(),
            invert: false,
        });
    }
    validate(&scene)?;
    Ok(PreparedSvgImageBox {
        scene,
        source_viewport,
        fitted_rectangle,
        source_blake3: blake3::hash(bytes).to_hex().to_string(),
    })
}
