// Share neutral coverage across disjoint device-space paths. Keep colors linear.
// Keep all scene IDs, clocks and validation intact. Bounds come from this sample's
// actual flattened geometry, so a rig crossing automatically splits the run.
use super::*;
use vello::kurbo::{Rect, Shape};

pub(super) fn eligible(layer: &Layer) -> bool {
    flat_shape(layer) && layer.effects.is_empty()
}

fn flat_shape(layer: &Layer) -> bool {
    matches!(
        layer.content,
        Content::Rect { .. } | Content::Circle { .. } | Content::Vector { .. }
    ) && layer.mask.is_none()
        && layer.backdrop.is_none()
        && layer.sampling.is_none()
}

// Hash the same validated stop table and local geometry that the GPU reads.
// Placement (including the inverse transform) belongs to the caller's key.
pub(super) fn hash_gradient(hash: &mut blake3::Hasher, layer: &Layer) -> Result<(), RenderError> {
    hash.update(&[u8::from(layer.gradient.is_some())]);
    if let Some(gradient) = &layer.gradient {
        let mut params = Parameters::new(1, 1);
        params.gradient_scaled(gradient, 1.0, [0., 0.])?;
        // Geometry and interpolation flags start at 64, followed by 16 stops.
        hash.update(&params.bytes[64..128 + 16 * 32]);
    }
    Ok(())
}

// Filtered layers keep their own paint pass and never join an unfiltered batch.
pub(super) fn incremental_filter(layer: &Layer) -> bool {
    matches!(layer.effects.as_slice(), [Effect::Blur { sigma } | Effect::Glow { sigma, .. }] if *sigma > 0.)
        && flat_shape(layer)
}

fn separated(a: Rect, b: Rect) -> bool {
    // Leave a pixel of coverage guard on either side of each edge.
    a.x1 + 2. <= b.x0 || b.x1 + 2. <= a.x0 || a.y1 + 2. <= b.y0 || b.y1 + 2. <= a.y0
}

struct PaintRegion {
    color: [f32; 4],
    opacity: f64,
    gradient: bool,
    bounds: Rect,
    params: Parameters,
}

pub(super) fn guarded(area: Rect, visual: VisualView<'_>) -> Rect {
    // Blends read a two-pixel guard. Two colors may never read each other's ink.
    let x = |n: f64| n.clamp(0., f64::from(visual.width));
    let y = |n: f64| n.clamp(0., f64::from(visual.height));
    Rect::new(
        x(area.x0.floor() - 2.),
        y(area.y0.floor() - 2.),
        x(area.x1.ceil() + 2.),
        y(area.y1.ceil() + 2.),
    )
}

pub(super) fn fill_path(fill: &crate::vector::PreparedFill) -> BezPath {
    let mut path = BezPath::new();
    for contour in &fill.contours {
        let Some(first) = contour.first() else {
            continue;
        };
        path.move_to(*first);
        for point in &contour[1..] {
            path.line_to(*point);
        }
        path.close_path();
    }
    path
}

pub(super) fn primitive(content: &Content, affine: Affine) -> Result<BezPath, RenderError> {
    let source = match content {
        Content::Rect {
            width,
            height,
            radius,
        } => crate::rounded_rectangle(*width, *height, *radius)?,
        Content::Circle { radius } => tiny_skia::PathBuilder::from_circle(0., 0., *radius as f32)
            .ok_or(RenderError::InvalidGeometry)?,
        _ => return Err(RenderError::InvalidGeometry),
    };
    vector_path(&source, affine)
}

impl GpuRenderer {
    pub(super) fn try_local_gaussian(
        &mut self,
        prepared: &crate::PreparedFrame<'_>,
        visual: VisualView<'_>,
        value: &Evaluated<'_>,
        key: &str,
        damage: Option<Rect>,
    ) -> Result<bool, RenderError> {
        let layer = value.layer;
        let [effect] = layer.effects.as_slice() else {
            return Ok(false);
        };
        let (Effect::Blur { sigma } | Effect::Glow { sigma, .. }) = effect else {
            return Ok(false);
        };
        if *sigma == 0.0
            || !self.fuse_effects()
            || layer.mask.is_some()
            || layer.backdrop.is_some()
            || layer.sampling.is_some()
            || visual.pixel_canvas.is_some()
        {
            return Ok(false);
        }
        // Use the same transformed paths as the coverage rasterizer, including
        // rounded corners, subpixel transforms and all normalized contours.
        let bounds = match &layer.content {
            Content::Rect { .. } | Content::Circle { .. } => {
                primitive(&layer.content, value.affine)?.bounding_box()
            }
            Content::Vector { .. } => {
                let vector = prepared.vector(self.sample_index, key)?;
                let Some(fills) = vector.gpu_fills.as_ref() else {
                    return Ok(false);
                };
                let mut points = fills
                    .iter()
                    .flat_map(|f| f.contours.iter().flatten())
                    .copied();
                let Some(first) = points.next() else {
                    return Ok(false);
                };
                points.fold(Rect::from_points(first, first), |bounds, p| {
                    bounds.union_pt(p)
                })
            }
            _ => return Ok(false),
        };
        if !bounds.is_finite() {
            return Ok(false);
        }
        let mut params = Parameters::content(visual, value, false, (1, 1))?;
        let radius = params.gaussian(*sigma)?;
        let output = guarded(bounds.inset(f64::from(radius)), visual);
        // Never blend unchanged translucent edges twice. Only the output is
        // clipped here, while horizontal and vertical taps retain full support.
        let output = damage.map_or(output, |dirty| output.intersect(dirty));
        let (x, y, w, h) = (
            output.x0 as u32,
            output.y0 as u32,
            output.width() as u32,
            output.height() as u32,
        );
        if damage.is_none() && w == visual.width && h == visual.height {
            return Ok(false);
        }
        self.profile.gaussian_pixels_skipped +=
            u64::from(visual.width) * u64::from(visual.height) - u64::from(w) * u64::from(h);
        if w == 0 || h == 0 {
            return Ok(true);
        }
        // Vertical taps must never read the previous layer's scratch values.
        let top = y.saturating_sub(radius);
        let rows = (y + h + radius).min(visual.height) - top;
        params.coverage_region(x, top, w, rows, [0, 0]);
        self.dispatch_region("horizontal_region", &params, w, rows)?;
        params.coverage_region(x, y, w, h, [0, 0]);
        if let Effect::Glow {
            color, intensity, ..
        } = effect
        {
            params.color(112, premultiply_srgb(*color));
            params.f32(108, *intensity as f32);
            params.u32(92, 1);
            self.profile.direct_glow_passes += 1;
        } else {
            params.u32(92, 0);
            self.profile.direct_blur_passes += 1;
        }
        self.dispatch_region("vertical_region", &params, w, h)?;
        self.dispatch_region("composite_region", &params, w, h)?;
        Ok(true)
    }

    pub(super) fn try_coverage_run(
        &mut self,
        prepared: &crate::PreparedFrame<'_>,
        visual: VisualView<'_>,
        items: &[rve_scene::EvaluatedLayer<'_, FrameSample>],
        scope: &str,
        damage: Option<Rect>,
    ) -> Result<usize, RenderError> {
        let first = items[0].layer;
        if !eligible(first) {
            return Ok(0);
        }
        let mut bounds = Vec::new();
        let mut commands = 0;
        let mut paints: Vec<PaintRegion> = Vec::new();
        for (index, item) in items.iter().take(128).enumerate() {
            let layer = item.layer;
            if !eligible(layer) {
                break;
            }
            let key = crate::scoped_layer_key(scope, &layer.id);
            let place = prepared.placement(self.sample_index, &key)?;
            if place.is_empty() {
                break;
            }
            // Equal ink with different fades must not share a blend.
            let opacity = place.transform.opacity;
            // Gradients with equal tints can still have different local origins.
            let gradient = layer.gradient.is_some();
            let append = !gradient
                && paints
                    .last()
                    .is_some_and(|p| !p.gradient && p.color == layer.color && p.opacity == opacity);
            // Leave a subsequent same-color run intact. It can share a single blend.
            if index > 0
                && !append
                && !gradient
                && items.get(index + 1).is_some_and(|next| {
                    next.layer.gradient.is_none() && next.layer.color == layer.color
                })
            {
                break;
            }
            let path = if matches!(layer.content, Content::Vector { .. }) {
                let vector = prepared.vector(self.sample_index, &key)?;
                let Some([fill]) = vector.gpu_fills.as_deref() else {
                    break;
                };
                fill_path(fill)
            } else {
                primitive(&layer.content, place.affine)?
            };
            commands += path.elements().len();
            if commands > 16384 || path.elements().is_empty() {
                break;
            }
            let area = path.bounding_box();
            if !area.is_finite() || bounds.iter().any(|b| !separated(*b, area)) {
                break;
            }
            let mut region = guarded(area, visual);
            if append {
                region = paints.last().unwrap().bounds.union(region);
            } else if !paints.is_empty()
                && (region.is_zero_area() || paints[0].bounds.is_zero_area())
            {
                // An invisible run needs no raster pass of its own.
                break;
            }
            if paints
                .iter()
                .take(paints.len() - usize::from(append))
                .any(|paint| {
                    let overlap = paint.bounds.intersect(region);
                    overlap.width() > 0. && overlap.height() > 0.
                })
            {
                break;
            }
            // Keep individual placement validation even when the paint is shared.
            let value = Evaluated {
                layer,
                transform: place.transform,
                affine: place.affine,
                mask: None,
                liquid: None,
                mask_liquid: None,
            };
            let parameters = Parameters::content(visual, &value, false, (1, 1))?;
            if bounds.is_empty() {
                self.reset_vector_scene();
            }
            if append {
                let paint = paints.last_mut().unwrap();
                paint.bounds = region;
            } else {
                paints.push(PaintRegion {
                    color: layer.color,
                    opacity,
                    gradient,
                    bounds: region,
                    params: parameters,
                });
            }
            self.vector_scene.fill(
                Fill::NonZero,
                VectorAffine::IDENTITY,
                vello::peniko::Color::from_rgb8(255, 255, 255),
                None,
                &path,
            );
            bounds.push(area);
        }
        if !paints.is_empty() {
            // Clip destination writes as well as raster extents. Replaying an
            // overlapping translucent layer outside the restored area is wrong.
            if let Some(rect) = damage {
                for paint in &mut paints {
                    paint.bounds = paint.bounds.intersect(rect);
                }
                if paints.iter().all(|p| p.bounds.is_zero_area()) {
                    self.profile.skipped_layers += bounds.len() as u64;
                    return Ok(bounds.len());
                }
            }
            // Keep the original device origin: rebasing fractional edges can
            // change Area AA rounding. Only the blend can skip the near edges.
            let visible = paints
                .iter()
                .filter(|p| p.bounds.width() > 0. && p.bounds.height() > 0.);
            if let Some(extent) = visible.clone().map(|p| p.bounds).reduce(|a, b| a.union(b)) {
                self.render_vector_coverage_size(extent.x1 as u32, extent.y1 as u32)?;
                self.profile.coverage_color_passes_saved +=
                    visible.count().saturating_sub(1) as u64;
            }
            let mut shared_bindings = None;
            let mut staged_bindings = None;
            for PaintRegion {
                bounds: region,
                opacity,
                gradient,
                mut params,
                ..
            } in paints
            {
                let (left, top) = (region.x0 as u32, region.y0 as u32);
                let (width, height) = (region.width() as u32, region.height() as u32);
                let pixels = u64::from(width) * u64::from(height);
                let full = u64::from(visual.width) * u64::from(visual.height);
                self.profile.coverage_skipped_pixels = self
                    .profile
                    .coverage_skipped_pixels
                    .saturating_add(full - pixels);
                if pixels == 0 {
                    continue;
                }
                params.coverage_region(left, top, width, height, [left, top]);
                let target = self.resources.as_ref().unwrap();
                if opacity != 1.0 || gradient {
                    // Avoid reassociating coverage * color * opacity on Metal.
                    self.profile.coverage_staged_pixels =
                        self.profile.coverage_staged_pixels.saturating_add(pixels);
                    let bindings = staged_bindings
                        .get_or_insert_with(|| self.bindings(target, self.current_asset_buffer()));
                    for entry in ["paint_coverage_region", "composite_region"] {
                        self.dispatch_bindings_size(entry, &params, bindings, width, height)?;
                    }
                    continue;
                }
                self.profile.coverage_fused_pixels =
                    self.profile.coverage_fused_pixels.saturating_add(pixels);
                let bindings = shared_bindings.get_or_insert_with(|| {
                    self.paint_bindings(
                        target,
                        self.current_asset_buffer(),
                        &target.scratch_b,
                        PaintRoute::Direct,
                    )
                });
                self.dispatch_bindings_size(
                    "paint_text_cluster",
                    &params,
                    bindings,
                    width,
                    height,
                )?;
            }
        }
        Ok(bounds.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, RendererInputs};
    use serde_json::json;

    #[test]
    fn shared_raster_separates_colors_guards_and_overlapping_motion() {
        // The blue circle first sits between two red rectangles. Their shared
        // blend reads the gap too, so it cannot share coverage with that circle.
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"palette",
        "width":143,"height":53,"fps":{"numerator":30,"denominator":1},
        "duration_frames":3,"seed":1,"background":[0.14,0.12,0.3,0.54],"fonts":[],
        "layers":[
            {"id":"a","color":[0.8,0.1,0.3,0.6],"content":{"type":"rect","width":10,"height":16},"transform":{"x":12.25,"y":11.75}},
            {"id":"b","color":[0.8,0.1,0.3,0.6],"content":{"type":"rect","width":10,"height":16},"transform":{"x":60.25,"y":11.75}},
            {"id":"c","color":[0.1,0.1,0.9,0.75],"content":{"type":"circle","radius":6},"transform":{"y":19},
              "animations":[{"property":"x","keyframes":[{"frame":0,"value":40},{"frame":1,"value":94},{"frame":2,"value":65}]}]},
            {"id":"d","color":[0.1,0.9,0.3,0.4],"content":{"type":"circle","radius":8.5},"transform":{"x":129.75,"y":24.5}}
        ]});
        let parse = |v: &serde_json::Value| {
            rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap()
        };
        let scene = parse(&doc);
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        for layer in doc["layers"].as_array_mut().unwrap() {
            layer["effects"] = json!([{"type":"blur","sigma":0.0}]);
        }
        let reference = parse(&doc);
        let mut total = 0;
        for (frame, saved) in [(0, 1), (1, 2), (2, 1), (1, 2)] {
            let actual = renderer.render(&scene, frame).unwrap();
            total += saved;
            let stats = renderer.gpu.as_ref().unwrap().profile_counters();
            assert_eq!(stats["coverage_color_passes_saved"], total);
            let expected = renderer.render(&reference, frame).unwrap();
            assert!(actual.rgba == expected.rgba, "frame {frame}");
        }
    }

    #[test]
    fn flat_blend_reads_device_texels_and_skips_offscreen_regions() {
        // A nonzero, non-tile-aligned origin must not sample the top-left texels.
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"corner",
        "width":331,"height":527,"fps":{"numerator":30,"denominator":1},
        "duration_frames":1,"seed":7,"background":[0.3,0.2,0.1,0.7],"fonts":[],
        "layers":[
            {"id":"near","color":[0.8,0.4,0.3,0.6],"content":{"type":"rect","width":7,"height":9},"transform":{"x":291.25,"y":503.75}},
            {"id":"edge","color":[0.8,0.4,0.3,0.6],"content":{"type":"circle","radius":6},"transform":{"x":329.5,"y":524.5}},
            {"id":"right","color":[0.4,0.1,0.5,1],"content":{"type":"circle","radius":5},"transform":{"x":380,"y":200}},
            {"id":"below","color":[0.6,0.1,0.5,1],"content":{"type":"circle","radius":5},"transform":{"x":210,"y":610}}
        ]});
        let parse = |v: &serde_json::Value| {
            rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap()
        };
        let scene = parse(&doc);
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let actual = renderer.render(&scene, 0).unwrap();
        let stats = renderer.gpu.as_ref().unwrap().profile_counters();
        assert_eq!(stats["coverage_passes_saved"], 1);
        assert_eq!(stats["coverage_fused_pixels"], (331 - 289) * (527 - 501));
        for layer in doc["layers"].as_array_mut().unwrap() {
            layer["effects"] = json!([{"type":"blur","sigma":0.0}]);
        }
        let reference = renderer.render(&parse(&doc), 0).unwrap();
        assert!(actual.rgba == reference.rgba);
    }

    #[test]
    fn cropped_blends_preserve_edges_and_never_read_stale_coverage() {
        // Prime all pixels, then hit different sub-tile extents and both clipping edges.
        let mut layers = vec![
            json!({"id":"base","content":{"type":"rect","width":133,"height":93},"color":[0.07,0.18,0.58,0.61]}),
        ];
        for (n, (x, y)) in [
            (6.75, 8.625),
            (-3., 6.),
            (-75., -9.),
            (90.4, 32.5),
            (127.75, 88.5),
            (24., 44.),
        ]
        .into_iter()
        .enumerate()
        {
            layers.push(json!({"id":format!("spot{n}"),"color":[0.83,0.42,0.05+n as f64/10.,0.55],"content":{"type":"circle","radius":9.5},"transform":{"x":x,"y":y,"scale_x":1.25,"scale_y":0.69,"rotation_degrees":18.25}}));
        }
        layers.push(json!({"id":"tail","color":[0.1,0.7,0.2,0.9],"content":{"type":"rect","width":32,"height":24},"transform":{"x":1.75,"y":9.25,"opacity":0.6}}));
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"regions","width":133,"height":93,"fps":{"numerator":30,"denominator":1},"duration_frames":2,"seed":1,"background":[0.1,0.2,0.3,0.25],"fonts":[],"layers":layers});
        let parse = |v: &serde_json::Value| {
            rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap()
        };
        let optimized = parse(&doc);
        let mut renderer =
            Renderer::new_with_inputs(&optimized, RendererInputs::default(), Backend::Gpu).unwrap();
        let first = renderer.render(&optimized, 0).unwrap();
        let counters = renderer.gpu.as_ref().unwrap().profile_counters();
        assert!(counters["coverage_skipped_pixels"] > 133 * 93);
        assert_eq!(
            counters["coverage_skipped_pixels"]
                + counters["coverage_fused_pixels"]
                + counters["coverage_staged_pixels"],
            8 * 133 * 93
        );
        for layer in doc["layers"].as_array_mut().unwrap() {
            layer["effects"] = json!([{"type":"blur","sigma":0.}]);
        }
        let reference = renderer.render(&parse(&doc), 0).unwrap();
        assert_eq!(first.rgba, reference.rgba);
        assert_eq!(renderer.render(&optimized, 1).unwrap().rgba, reference.rgba);
    }

    #[test]
    fn disjoint_coverage_matches_individual_passes_and_splits_on_contact() {
        let layers = vec![
            json!({"id":"one","color":[0.3,0.5,0.8,0.6],"content":{"type":"circle","radius":5.25},"transform":{"x":10.25,"y":13.125}}),
            json!({"id":"two","color":[0.3,0.5,0.8,0.6],"content":{"type":"rect","width":14,"height":12,"radius":2},"transform":{"x":32,"y":7.5,"rotation_degrees":13}}),
            json!({"id":"three","color":[0.3,0.5,0.8,0.6],"content":{"type":"vector","shape":{"fill":true,"source":{"type":"inline","path":{"commands":[{"type":"move","to":[61,5]},{"type":"line","to":[78,19]},{"type":"line","to":[59,21]},{"type":"close"}]}}}}}),
        ];
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"coverage","width":90,"height":40,"fps":{"numerator":30,"denominator":1},"duration_frames":2,"seed":1,"background":[0.1,0.2,0.3,0.5],"fonts":[],"layers":layers});
        for (x, saved) in [(32., 2), (9., 1)] {
            doc["layers"][1]["transform"]["x"] = json!(x);
            let source: Scene =
                rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap();
            let mut renderer =
                Renderer::new_with_inputs(&source, RendererInputs::default(), Backend::Gpu)
                    .unwrap();
            let merged = renderer.render(&source, 0).unwrap();
            assert_eq!(
                renderer.gpu.as_ref().unwrap().profile_counters()["coverage_passes_saved"],
                saved
            );
            // Zero blur is an identity that requires a separate paint pass.
            let mut separate = doc.clone();
            for layer in separate["layers"].as_array_mut().unwrap() {
                layer["effects"] = json!([{"type":"blur","sigma":0.}]);
            }
            let separate: Scene =
                rve_scene::parse_scene_bytes(&serde_json::to_vec(&separate).unwrap()).unwrap();
            assert_eq!(merged.rgba, renderer.render(&separate, 0).unwrap().rgba);
        }
    }
}
