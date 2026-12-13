//! Compile image fitting into clipped Scene18 compositions using captured dimensions.
use crate::{Element, VisualAsset, VisualAssetKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImageFit {
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}

fn transform_gradient(layer: &mut Value, sx: f64, sy: f64, id: &str) -> Result<(), String> {
    let Some(value) = layer.get("gradient") else {
        return Ok(());
    };
    // Validate authored coordinates before scaling, so a transform cannot hide
    // out-of-budget input that native Scene18 would otherwise reject.
    let probe = json!({"schema_version":18,"name":"gradient admission","width":1,"height":1,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],"layers":[{"id":"probe",
        "content":{"type":"rect","width":1,"height":1},"color":[1,1,1,1],"gradient":value}]});
    let bytes = serde_json::to_vec(&probe).map_err(|e| format!("gradient admission: {e}"))?;
    let scene =
        rve_scene::parse_scene_bytes(&bytes).map_err(|e| format!("invalid gradient: {e}"))?;
    scene
        .validate()
        .map_err(|e| format!("invalid gradient: {e:?}"))?;
    let mut gradient: rve_scene::Gradient =
        serde_json::from_value(value.clone()).map_err(|e| format!("invalid gradient: {e}"))?;
    match &mut gradient {
        rve_scene::Gradient::Linear { start, end, .. }
        | rve_scene::Gradient::LinearSrgb { start, end, .. } => {
            // Preserve the gradient projection under independent viewport scales.
            // Its direction is a covector, so transform by inverse transpose.
            let d = [end[0] - start[0], end[1] - start[1]];
            let u = [d[0] / sx, d[1] / sy];
            let length = d[0].hypot(d[1]);
            let inverse_length = u[0].hypot(u[1]);
            let ratio = length / inverse_length;
            let factor = ratio * ratio;
            let origin = [start[0] * sx, start[1] * sy];
            let target = [origin[0] + u[0] * factor, origin[1] + u[1] * factor];
            if !origin.iter().chain(target.iter()).all(|n| n.is_finite()) {
                return Err(format!("element `{id}` gradient transform is not finite"));
            }
            *start = origin;
            *end = target;
        }
        rve_scene::Gradient::Radial { center, radius, .. } => {
            if sx != sy {
                return Err(format!(
                    "element `{id}` cannot combine gradient with fitted image/SVG composition: nonuniform radial scaling requires an elliptical gradient"
                ));
            }
            center[0] *= sx;
            center[1] *= sy;
            *radius *= sx;
            if !center
                .iter()
                .chain(std::iter::once(&*radius))
                .all(|n| n.is_finite())
            {
                return Err(format!("element `{id}` gradient transform is not finite"));
            }
        }
    }
    layer["gradient"] =
        serde_json::to_value(gradient).map_err(|e| format!("gradient encoding: {e}"))?;
    Ok(())
}

pub(crate) struct FitCompiler<'a> {
    root: &'a Path,
    sizes: BTreeMap<String, [f64; 2]>,
    bytes_read: u64,
    composition_pixels: u64,
    count: usize,
}

impl<'a> FitCompiler<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Self {
            root,
            sizes: BTreeMap::new(),
            bytes_read: 0,
            composition_pixels: 0,
            count: 0,
        }
    }

    fn source_size(&mut self, asset: &VisualAsset) -> Result<[f64; 2], String> {
        if let Some(size) = self.sizes.get(&asset.id) {
            return Ok(*size);
        }
        let limits = rve_scene::ResourceLimits::default();
        if self.sizes.len() >= limits.max_assets {
            return Err("fit asset count exceeds scene limit".into());
        }
        let format_limit = match asset.kind {
            VisualAssetKind::Png => rve_graphics::MAX_PNG_INPUT_BYTES,
            VisualAssetKind::Svg => rve_graphics::MAX_SVG_INPUT_BYTES,
            VisualAssetKind::Clip => return Err("video clip fitting is not supported".into()),
            VisualAssetKind::Hdr => return Err("HDR environment fitting is not supported".into()),
        };
        let limit = limits.max_asset_bytes.min(format_limit as u64);
        // Use the existing rooted, bounded asset reader; do not fetch URLs or follow escaped paths.
        let bytes = rve_graphics::read_project_asset(self.root, Path::new(&asset.path), limit)
            .map_err(|error| format!("fit asset `{}`: {error}", asset.id))?;
        self.bytes_read = self
            .bytes_read
            .checked_add(bytes.len() as u64)
            .ok_or("fit source byte count overflow")?;
        if self.bytes_read > limits.max_total_asset_bytes {
            return Err("fit assets exceed aggregate source byte limit".into());
        }
        let size = match asset.kind {
            VisualAssetKind::Png => {
                let image = rve_graphics::rasterize_png(&bytes, &Default::default())
                    .map_err(|e| format!("fit PNG `{}`: {e}", asset.id))?;
                [f64::from(image.width), f64::from(image.height)]
            }
            VisualAssetKind::Svg => {
                rve_graphics::prepare_svg_raster(&bytes, 1, 1, &Default::default())
                    .map_err(|e| format!("fit SVG `{}`: {e}", asset.id))?
                    .source_viewport_size()
            }
            VisualAssetKind::Clip => return Err("video clip fitting is not supported".into()),
            VisualAssetKind::Hdr => return Err("HDR environment fitting is not supported".into()),
        };
        self.sizes.insert(asset.id.clone(), size);
        Ok(size)
    }

    /// Replace one fitted visual with a bounded clipped child composition.
    pub(crate) fn apply(
        &mut self,
        element: &Element,
        assets: &[VisualAsset],
        layer: &mut Value,
        duration: u32,
    ) -> Result<Option<Value>, String> {
        let Some(mode) = element.fit else {
            return Ok(None);
        };
        if !matches!(element.kind.as_str(), "image" | "svg") {
            return Err(format!(
                "element `{}` fit requires image or svg",
                element.id
            ));
        }
        // PNG fill is the legacy direct raster path and must remain unchanged.
        if mode == ImageFit::Fill && element.kind == "image" {
            return Ok(None);
        }
        let asset_id = element
            .asset
            .as_deref()
            .ok_or("fitted image requires asset")?;
        let asset = assets
            .iter()
            .find(|a| a.id == asset_id)
            .ok_or("fitted image asset not found")?;
        let w = f64::from(element.width.ok_or("fit requires width")?);
        let h = f64::from(element.height.ok_or("fit requires height")?);
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && w <= 16_384.0 && h <= 16_384.0)
        {
            return Err("fit box dimensions must be positive and at most 16384".into());
        }
        let cw = w.ceil() as u32;
        let ch = h.ceil() as u32;
        let viewport_sx = f64::from(cw) / w;
        let viewport_sy = f64::from(ch) / h;
        // A radial field stays circular when the composition uses a uniform
        // transform. Clip fractional viewport padding inside the child instead.
        let use_child_clip = viewport_sx != viewport_sy
            && layer
                .get("gradient")
                .and_then(|value| value.get("type"))
                .and_then(Value::as_str)
                == Some("radial");
        let (sx, sy) = if use_child_clip {
            (1.0, 1.0)
        } else {
            (viewport_sx, viewport_sy)
        };
        // Keep paint after composition sampling; only its local coordinates change.
        transform_gradient(layer, sx, sy, &element.id)?;
        let source = self.source_size(asset)?;
        let limits = rve_scene::ResourceLimits::default();
        self.count = self.count.checked_add(1).ok_or("fit count overflow")?;
        self.composition_pixels = self
            .composition_pixels
            .checked_add(u64::from(cw) * u64::from(ch))
            .ok_or("fit viewport budget overflow")?;
        if self.count > limits.max_compositions
            || self.composition_pixels > limits.max_composition_pixels
        {
            return Err("fit viewport count or pixel budget exceeded".into());
        }
        let contain = (w / source[0]).min(h / source[1]);
        let scale = match mode {
            ImageFit::Fill => 1.0,
            ImageFit::Contain => contain,
            ImageFit::Cover => (w / source[0]).max(h / source[1]),
            ImageFit::None => 1.0,
            ImageFit::ScaleDown => contain.min(1.0),
        };
        let (fw, fh) = if mode == ImageFit::Fill {
            (w, h)
        } else {
            (source[0] * scale, source[1] * scale)
        };
        if !(fw.is_finite() && fh.is_finite() && fw > 0.0 && fh > 0.0) {
            return Err("fit yielded invalid dimensions".into());
        }
        let mut inner_content = layer
            .get("content")
            .cloned()
            .ok_or("fit layer lacks content")?;
        let actual_width = fw * sx;
        let actual_height = fh * sy;
        // SVG rasterization preserves its source aspect; compensate via child scale
        // for a fill stretch or fractional parent viewport conversion.
        let (content_width, content_height, child_scale_y) = if element.kind == "svg" {
            let natural_height = actual_width * source[1] / source[0];
            (actual_width, natural_height, actual_height / natural_height)
        } else {
            (actual_width, actual_height, 1.0)
        };
        if ![content_width, content_height, child_scale_y]
            .iter()
            .all(|n| n.is_finite() && *n > 0.0)
        {
            return Err("fit produced invalid child geometry".into());
        }
        inner_content["width"] = json!(content_width);
        inner_content["height"] = json!(content_height);
        let child_id = format!("motion-fit-{}", self.count);
        let mut child = json!({"id":child_id,"width":cw,"height":ch,"duration_frames":duration,"background":[0,0,0,0],"layers":[{
            "id":"visual","content":inner_content,"color":[1,1,1,1],
            "transform":{"x":(w-fw)*0.5*sx,"y":(h-fh)*0.5*sy,"scale_y":child_scale_y},"animations":[],"start_frame":0
        }]});
        if use_child_clip {
            // Masks are in the child composition's owner space, independently
            // of the content transform and of the animated parent instance.
            child["layers"][0]["mask"] = json!({"content":{"type":"rect","width":w,"height":h}});
        }
        layer["content"] = json!({"type":"composition","composition":child_id});
        if let Some(anchor) = layer["transform"].get("anchor").and_then(Value::as_array) {
            let x = anchor
                .first()
                .and_then(Value::as_f64)
                .ok_or("invalid fit anchor")?;
            let y = anchor
                .get(1)
                .and_then(Value::as_f64)
                .ok_or("invalid fit anchor")?;
            let scaled = [x * sx, y * sy];
            // Fractional viewports use child coordinates; keep the authored center fixed.
            for (axis, offset) in [("x", x - scaled[0]), ("y", y - scaled[1])] {
                let value = layer["transform"][axis]
                    .as_f64()
                    .ok_or("invalid fit position")?;
                layer["transform"][axis] = json!(value + offset);
                if let Some(tracks) = layer["animations"].as_array_mut() {
                    for track in tracks.iter_mut().filter(|track| track["property"] == axis) {
                        if let Some(keys) = track["keyframes"].as_array_mut() {
                            for key in keys {
                                let value =
                                    key["value"].as_f64().ok_or("invalid fit position key")?;
                                key["value"] = json!(value + offset);
                            }
                        }
                    }
                }
            }
            layer["transform"]["anchor"] = json!(scaled);
        }
        // Scene transforms apply T*R*S. The reciprocal factor restores the exact
        // fractional box while preserving all existing parent scale animations.
        for (property, correction) in [("scale_x", 1.0 / sx), ("scale_y", 1.0 / sy)] {
            layer["transform"][property] = json!(correction);
            if let Some(tracks) = layer["animations"].as_array_mut() {
                for track in tracks
                    .iter_mut()
                    .filter(|track| track["property"] == property)
                {
                    if let Some(keys) = track["keyframes"].as_array_mut() {
                        for key in keys {
                            let v = key["value"].as_f64().ok_or("invalid fit scale key")?;
                            key["value"] = json!(v * correction);
                        }
                    }
                }
            }
        }
        Ok(Some(child))
    }
}
