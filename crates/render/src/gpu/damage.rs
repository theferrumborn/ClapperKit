// Root accumulator and resolved output survive readback. Keep metadata
// beside its owning allocation, so resizing and eviction invalidate together.
use super::*;
use vello::kurbo::{Rect, Shape};

// Match damage_pixel in composite.wgsl. Slots stay contiguous and disjoint.
#[derive(Clone, Copy, Default)]
pub(super) struct Regions {
    slots: [Rect; 4],
}

impl Regions {
    pub fn empty(&self) -> bool {
        self.slots[0].is_zero_area()
    }

    fn active(&self) -> impl Iterator<Item = Rect> + '_ {
        self.slots.iter().copied().take_while(|r| !r.is_zero_area())
    }

    fn merge(&mut self, i: usize, j: usize) {
        self.slots[i] = self.slots[i].union(self.slots[j]);
        self.slots[j..].rotate_left(1);
        self.slots[3] = Rect::ZERO;
    }

    fn add(&mut self, rect: Rect) {
        if rect.is_zero_area() {
            return;
        }
        // Prefer an existing overlapping slot, otherwise consume an empty
        // slot before expanding the cheapest rectangle under pressure.
        let mut best = 0;
        let mut cost = f64::INFINITY;
        for (i, r) in self.slots.iter().enumerate() {
            if r.is_zero_area() || !r.intersect(rect).is_zero_area() {
                best = i;
                break;
            }
            let growth = r.union(rect).area() - r.area();
            if growth < cost {
                cost = growth;
                best = i;
            }
        }
        let slot = &mut self.slots[best];
        *slot = if slot.is_zero_area() {
            rect
        } else {
            slot.union(rect)
        };
    }

    fn bounds(&self) -> Rect {
        self.active()
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::ZERO)
    }

    pub fn envelope(self) -> [u32; 4] {
        let r = self.bounds();
        [
            r.x0 as u32,
            r.y0 as u32,
            r.width() as u32,
            r.height() as u32,
        ]
    }

    pub fn pixels(self) -> u64 {
        self.active().map(|r| r.area() as u64).sum()
    }

    fn grid(&self) -> [u32; 2] {
        self.active().fold([0, 0], |[w, h], r| {
            [w.max(r.width() as u32), h + r.height() as u32]
        })
    }

    pub fn pack(self, p: &mut Parameters) -> [u32; 2] {
        // The root restore/resolve kernels have no liquid effects. Reuse
        // their four leading blob vectors without growing the uniform ring.
        for (i, r) in self.slots.iter().enumerate() {
            for (k, v) in [r.x0, r.y0, r.width(), r.height()].into_iter().enumerate() {
                p.f32(FX_BASE + 64 + 16 * i + 4 * k, v as f32);
            }
        }
        self.grid()
    }
}

pub(super) struct History {
    base: blake3::Hash,
    items: Vec<(blake3::Hash, Rect)>,
    pub(super) hidden: Vec<bool>,
}

// Shaped and canvas plans include their glyph masks and local transforms.
// Legacy text has no plan digest. Hash its actual glyphs, never Arc addresses
// that could be recycled after the prepared frame has been released.
fn text_bounds(
    prepared: &crate::PreparedFrame<'_>,
    sample: usize,
    key: &str,
    visual: VisualView<'_>,
    affine: Affine,
    hash: &mut blake3::Hasher,
) -> Option<Rect> {
    let mut bounds = None::<Rect>;
    let mut include = |(left, top, right, bottom): (u32, u32, u32, u32)| {
        if left < right && top < bottom {
            let rect = Rect::new(left.into(), top.into(), right.into(), bottom.into());
            bounds = Some(bounds.map_or(rect, |prior| prior.union(rect)));
        }
    };
    let (w, h) = (visual.width, visual.height);
    if let Some(digest) = prepared.text_digest(sample, key) {
        hash.update(b"text-plan");
        hash.update(digest.as_bytes());
        if let Some(canvas) = prepared.canvas_text(sample, key) {
            let matrix = crate::text_plan::compose_affines(affine, canvas.affine);
            for glyph in canvas
                .layout
                .glyphs
                .iter()
                .filter_map(|g| g.bitmap.as_ref())
            {
                include(crate::glyph_coverage_bounds(glyph, matrix, w, h));
            }
        } else {
            let text = prepared.prepared_text(sample, key).ok()?;
            for draw in &text.draws {
                let matrix = crate::text_plan::compose_affines(affine, draw.affine);
                if matrix.determinant().abs() < f64::MIN_POSITIVE || draw.color[3] <= 0. {
                    continue;
                }
                let ([x0, x1, y0, y1], _) =
                    crate::cluster_coverage_bounds(&text.layout, draw.cluster, matrix, w, h);
                include((x0, y0, x1, y1));
            }
        }
    } else {
        hash.update(b"text-glyphs");
        for glyph in prepared.legacy_text(sample, key).ok()?.iter() {
            hash.update(&glyph.x.to_le_bytes());
            hash.update(&glyph.y.to_le_bytes());
            hash.update(&glyph.width.to_le_bytes());
            hash.update(&glyph.height.to_le_bytes());
            hash.update(bytemuck::cast_slice(&glyph.pixels));
            include(crate::glyph_coverage_bounds(glyph, affine, w, h));
        }
    }
    Some(bounds.map_or(Rect::ZERO, |r| coverage_batch::guarded(r, visual)))
}

impl History {
    pub(super) fn outside(&self, index: usize, damage: Option<Rect>) -> bool {
        damage.is_some_and(|rect| {
            let offset = self.hidden.len() - self.items.len();
            index >= offset && self.items[index - offset].1.intersect(rect).is_zero_area()
        })
    }

    pub(super) fn capture(
        prepared: &crate::PreparedFrame<'_>,
        tree: &EvaluatedVisual<'_, FrameSample>,
        prefix: Option<(usize, blake3::Hash)>,
        sample: usize,
        allow_filters: bool,
    ) -> Option<Self> {
        if tree.visual.pixel_canvas.is_some() || tree.layers.len() > 1024 {
            return None;
        }
        let mut base = blake3::Hasher::new();
        for value in tree.visual.background {
            base.update(&value.to_le_bytes());
        }
        if let Some((_, hash)) = prefix {
            base.update(hash.as_bytes());
        }
        let layers = &tree.layers[prefix.map_or(0, |(n, _)| n)..];
        if layers.iter().any(|item| {
            !text_rows::scratch_free(item.layer)
                && !(allow_filters && coverage_batch::incremental_filter(item.layer))
        }) {
            return None;
        }
        let mut items = Vec::with_capacity(layers.len());
        let mut covers = Vec::new();
        for item in layers {
            let layer = item.layer;
            let key = crate::scoped_layer_key("root", &layer.id);
            let pose = prepared.placement(sample, &key).ok()?;
            // Only admit layers guaranteed to use the bounded coverage compositor.
            if pose.is_empty() {
                return None;
            }
            let mut hash = blake3::Hasher::new();
            coverage_batch::hash_gradient(&mut hash, layer).ok()?;
            hash.update(prepared.placement_digest(sample, &key)?.as_bytes());
            for value in layer.color {
                hash.update(&value.to_le_bytes());
            }
            if matches!(layer.content, Content::Text { .. }) {
                let bounds =
                    text_bounds(prepared, sample, &key, tree.visual, pose.affine, &mut hash)?;
                items.push((hash.finalize(), bounds));
                continue;
            }
            // A changed kernel dirties both the old and the new halo, even
            // when the geometry and its placement are unchanged.
            let support = match layer.effects.as_slice() {
                [] => 0.,
                [Effect::Blur { sigma }] => {
                    hash.update(b"blur");
                    hash.update(&sigma.to_le_bytes());
                    crate::paint::gaussian_radius(*sigma).ok()? as f64
                }
                [
                    Effect::Glow {
                        sigma,
                        color,
                        intensity,
                    },
                ] => {
                    hash.update(b"glow");
                    hash.update(&sigma.to_le_bytes());
                    hash.update(&intensity.to_le_bytes());
                    for c in color {
                        hash.update(&c.to_le_bytes());
                    }
                    crate::paint::gaussian_radius(*sigma).ok()? as f64
                }
                _ => return None,
            };
            let path = match &layer.content {
                Content::Vector { .. } => {
                    let v = prepared.vector(sample, &key).ok()?;
                    let [fill] = v.gpu_fills.as_deref()? else {
                        return None;
                    };
                    hash.update(b"vector");
                    hash.update(prepared.geometry_digest(sample, &key)?.as_bytes());
                    coverage_batch::fill_path(fill)
                }
                Content::Rect {
                    width,
                    height,
                    radius,
                } => {
                    hash.update(b"rect");
                    for value in [width, height, radius] {
                        hash.update(&value.to_le_bytes());
                    }
                    coverage_batch::primitive(&layer.content, pose.affine).ok()?
                }
                Content::Circle { radius } => {
                    hash.update(b"circle");
                    hash.update(&radius.to_le_bytes());
                    coverage_batch::primitive(&layer.content, pose.affine).ok()?
                }
                _ => return None,
            };
            let bounds = path.bounding_box();
            if path.elements().is_empty() || path.elements().len() > 16384 || !bounds.is_finite() {
                return None;
            }
            // Only opaque axis-aligned interiors can hide earlier ink.
            if layer.effects.is_empty()
                && layer.gradient.is_none()
                && pose.transform.opacity == 1.0
                && matches!(layer.content, Content::Rect { radius: 0.0, .. })
                && layer.color[3] == 1.0
                && pose.affine.b == 0.
                && pose.affine.c == 0.
                && bounds.width() > 4.
                && bounds.height() > 4.
                && [bounds.x0, bounds.x1, bounds.y0, bounds.y1]
                    .iter()
                    .all(|v| v.abs() < 65536.)
            {
                covers.push((items.len(), bounds.inset(-2.)));
            }
            items.push((
                hash.finalize(),
                coverage_batch::guarded(bounds.inset(support), tree.visual),
            ));
        }
        let mut hidden = vec![false; tree.layers.len()];
        let offset = hidden.len() - items.len();
        for (i, (_, ink)) in items.iter().enumerate() {
            // A bounded scan can miss opportunities, never visible content.
            hidden[offset + i] = ink.is_zero_area()
                || covers
                    .iter()
                    .rev()
                    .take(16)
                    .any(|(j, cover)| *j > i && cover.intersect(*ink) == *ink);
        }
        Some(Self {
            base: base.finalize(),
            items,
            hidden,
        })
    }

    pub(super) fn window(&self, index: usize, regions: Regions) -> Rect {
        regions
            .active()
            .find(|&rect| !self.outside(index, Some(rect)))
            .unwrap_or(regions.slots[0])
    }

    pub(super) fn changed(&self, old: &Self) -> Option<Regions> {
        if self.base != old.base {
            return None;
        }
        let mut dirty = Regions::default();
        // Compare painter positions, including both extents of moves and cuts.
        for i in 0..self.items.len().max(old.items.len()) {
            let a = self.items.get(i);
            let b = old.items.get(i);
            // If ink is hidden in both draws, its movement cannot change the output.
            // A changing occluder still contributes its own old and new bounds.
            let invisible = |h: &Self| {
                h.hidden
                    .get(h.hidden.len() - h.items.len() + i)
                    .copied()
                    .unwrap_or(true)
            };
            if a == b || (invisible(self) && invisible(old)) {
                continue;
            }
            for (_, bounds) in a.into_iter().chain(b) {
                dirty.add(*bounds);
            }
        }
        // Merging can bridge a previously independent draw, so rescan
        // after each merge. Four slots bound this to three reductions.
        while !dirty.slots[1].is_zero_area() {
            let [w, h] = dirty.grid();
            let bounds = dirty.bounds();
            if 2. * f64::from(w) * f64::from(h) >= bounds.area() {
                dirty.slots = [bounds, Rect::ZERO, Rect::ZERO, Rect::ZERO];
                break;
            }
            let n = dirty.active().count();
            let collision = (0..n).find_map(|i| {
                (i + 1..n)
                    .find(|&j| !dirty.slots[i].intersect(dirty.slots[j]).is_zero_area())
                    .map(|j| (i, j))
            });
            let shared = || {
                self.items.iter().find_map(|(_, ink)| {
                    let mut hits =
                        (0..n).filter(|&i| !ink.intersect(dirty.slots[i]).is_zero_area());
                    Some((hits.next()?, hits.next()?))
                })
            };
            let Some((i, j)) = collision.or_else(shared) else {
                break;
            };
            dirty.merge(i, j);
        }
        Some(dirty)
    }
}

impl GpuRenderer {
    pub(super) fn restore_region(
        &mut self,
        visual: VisualView<'_>,
        regions: Regions,
        backdrop: bool,
    ) -> Result<(), RenderError> {
        let pixels = regions.pixels();
        self.profile.retained_pixels += u64::from(visual.width) * u64::from(visual.height) - pixels;
        if pixels == 0 {
            self.profile.unchanged_frames += 1;
            return Ok(());
        }
        let mut p = Parameters::new(visual.width, visual.height);
        p.color(0, premultiply_srgb(visual.background));
        let [width, height] = regions.pack(&mut p);
        p.u32(92, u32::from(backdrop));
        self.dispatch_region("restore_region", &p, width, height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, RendererInputs};
    use serde_json::{Value, json};

    #[test]
    fn gradient_history_tracks_stops_local_origins_and_transparent_covers() {
        let stops = json!([{"offset":0,"color":[0.91,0.15,0.4,0.25]},
            {"offset":0.42,"color":[0.27,0.63,0.81,0.88]},
            {"offset":1,"color":[0.1,0.05,0.7,1]}]);
        let linear = json!({"type":"linear","start":[0,1],"end":[117,44],"stops":stops});
        let radial = json!({"type":"radial","center":[18,17],"radius":23.5,"stops":stops});
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"gradient",
        "width":157,"height":83,"fps":{"numerator":30,"denominator":1},
        "duration_frames":8,"seed":7,"background":[0.04,0.2,0.15,0.4],"fonts":[],"layers":[
            {"id":"sky","content":{"type":"rect","width":157,"height":83},"gradient":linear},
            {"id":"moving","content":{"type":"circle","radius":5.5},"transform":{"y":26},
             "animations":[{"property":"x","keyframes":[{"frame":0,"value":20},{"frame":7,"value":134}]}]},
            {"id":"a","content":{"type":"rect","width":57,"height":53},"gradient":radial},
            {"id":"b","content":{"type":"rect","width":45,"height":44},"gradient":radial,
             "transform":{"x":95.25,"y":1.75,"rotation_degrees":7.5}},
            {"id":"flat","content":{"type":"circle","radius":9},"transform":{"x":68,"y":65}}
        ]});
        // Identical tints must never collapse different gradient coordinate systems.
        for layer in doc["layers"].as_array_mut().unwrap() {
            layer["color"] = json!([1, 1, 1, 1]);
        }
        let parse =
            |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
        let mut fast =
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap();
        let mut reference =
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap();
        for edit in 0..8 {
            match edit {
                1 => doc["layers"][0]["gradient"]["type"] = json!("linear_srgb"),
                2 => doc["layers"][0]["gradient"]["stops"][1]["offset"] = json!(0.65),
                3 => doc["layers"][0]["gradient"]["end"] = json!([10, 76]),
                4 => doc["layers"][2]["gradient"]["stops"][1]["color"][3] = json!(0.2),
                5 => doc["layers"][3]["gradient"]["center"] = json!([28, 13]),
                6 => doc["layers"][3]["transform"]["opacity"] = json!(0.63),
                7 => {
                    doc["output"] = json!({"temporal":{"type":"motion_blur","samples":4,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}})
                }
                _ => {}
            }
            let scene = parse(&doc);
            let mut full = doc.clone();
            // Bypass both retained history and shared rasterization for the oracle.
            for layer in full["layers"].as_array_mut().unwrap() {
                layer["effects"] = json!([{"type":"blur","sigma":0.}]);
            }
            let full = parse(&full);
            for n in [0, 1, 7, 3, 3, 0] {
                let actual = fast.render(&scene, n).unwrap();
                let expected = reference.render(&full, n).unwrap();
                assert_eq!(
                    actual
                        .rgba
                        .iter()
                        .zip(expected.rgba)
                        .position(|(a, b)| *a != b),
                    None,
                    "edit {edit} frame {n}"
                );
            }
        }
        let counters = fast.gpu_profile_counters();
        assert_eq!(counters["backdrop_stores"], 4);
        assert!(counters["backdrop_hits"] > 30);
        assert_eq!(counters["culled_layers"], 0);
        assert!(counters["reused_output_pixels"] > 157 * 83 * 6);
    }

    #[test]
    fn fading_cover_reveals_ink_and_preserves_separate_opacities() {
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"fade",
        "width":167,"height":83,"fps":{"numerator":30,"denominator":1},"duration_frames":9,
        "seed":7,"background":[0.2,0.11,0.5,0.37],"fonts":[],"layers":[
            {"id":"left","content":{"type":"circle","radius":8.25},"color":[1,0.3,0.6,0.67],
             "transform":{"x":20.25,"y":24.75,"opacity":0.22},
             "animations":[{"property":"x","keyframes":[{"frame":0,"value":18},{"frame":8,"value":44}]}]},
            {"id":"right","content":{"type":"circle","radius":8.25},"color":[1,0.3,0.6,0.67],
             "transform":{"x":115.75,"y":22.25,"opacity":0.93}},
            {"id":"cover","content":{"type":"rect","width":80,"height":60},"color":[0.4,0.1,0.9,1],
             "transform":{"x":1.5,"y":2.5},
             "animations":[{"property":"opacity","keyframes":[{"frame":0,"value":1},{"frame":2,"value":1},
               {"frame":6,"value":0},{"frame":8,"value":0.73}]}]},
            {"id":"edge","content":{"type":"rect","width":52,"height":28,"radius":4.5},
             "color":[0.15,0.77,0.37,0.71],"transform":{"x":70.25,"y":27.5,"rotation_degrees":-11.25,"opacity":0.61}}
        ]});
        let parse =
            |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
        let mut fast =
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap();
        let mut reference =
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap();
        for temporal in [false, true] {
            if temporal {
                doc["output"] = json!({"temporal":{"type":"motion_blur","samples":4,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
            }
            let scene = parse(&doc);
            // Force independent full-size paint and composition without changing the pixels.
            let mut full = doc.clone();
            for layer in full["layers"].as_array_mut().unwrap() {
                layer["effects"] = json!([{"type":"blur","sigma":0.}]);
            }
            let full = parse(&full);
            for n in [0, 1, 2, 3, 4, 5, 6, 7, 8, 8, 1, 6, 4] {
                let actual = fast.render(&scene, n).unwrap();
                let expected = reference.render(&full, n).unwrap();
                assert_eq!(
                    actual
                        .rgba
                        .iter()
                        .zip(expected.rgba)
                        .position(|(a, b)| *a != b),
                    None,
                    "frame {n}, temporal={temporal}"
                );
            }
        }
        let counters = fast.gpu_profile_counters();
        assert!(counters["coverage_staged_pixels"] > 0);
        assert!(counters["reused_output_pixels"] > 167 * 83);
        assert!(counters["culled_layers"] > 0);
        assert_eq!(
            reference.gpu_profile_counters()["coverage_staged_pixels"],
            0
        );
    }

    #[test]
    fn retained_gaussian_tracks_old_halo_and_clips_stationary_overlay() {
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"halo","width":194,"height":94,
        "fps":{"numerator":30,"denominator":1},"duration_frames":12,"seed":0,
        "background":[0.13,0.24,0.35,0.61],"fonts":[],"layers":[
            {"id":"dot","content":{"type":"circle","radius":6.25},"color":[1,0.1,0,1],
             "transform":{"x":15,"y":45},"effects":[{"type":"blur","sigma":3.5}],
             "animations":[{"property":"x","keyframes":[{"frame":0,"value":-4},{"frame":11,"value":185}]}]},
            {"id":"panel","content":{"type":"rect","width":92,"height":32},
             "color":[0.2,0.9,0.7,0.42],"transform":{"x":39.25,"y":19.5,"rotation_degrees":7.5,"opacity":0.63},
             "effects":[{"type":"glow","sigma":2.5,"color":[1,0.3,0.4,0.8],"intensity":1.0}]}
        ]});
        let parse =
            |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
        let make = || {
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap()
        };
        let (mut fast, mut reference) = (make(), make());
        reference.gpu.as_mut().unwrap().separate_mask_effects = true;
        // A stationary translucent glow must only reblend where the lower ink moved.
        for step in 0..7 {
            match step {
                1 => doc["layers"][0]["effects"][0]["sigma"] = json!(0.45),
                2 => doc["layers"][1]["effects"][0]["intensity"] = json!(0.22),
                3 => doc["layers"][1]["effects"][0]["color"][0] = json!(0.15),
                4 => doc["layers"][1]["effects"][0] = json!({"type":"blur","sigma":2.5}),
                5 => doc["layers"][1]["effects"][0]["sigma"] = json!(3.75),
                6 => {
                    doc["output"] = json!({"temporal":{"type":"motion_blur","samples":4,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}})
                }
                _ => {}
            }
            let scene = parse(&doc);
            for n in [4, 5, 5, 0, 11, 8, 4] {
                let actual = fast.render(&scene, n).unwrap();
                let expected = reference.render(&scene, n).unwrap();
                assert_eq!(
                    actual
                        .rgba
                        .iter()
                        .zip(expected.rgba)
                        .position(|(a, b)| *a != b),
                    None,
                    "step {step}, frame {n}"
                );
            }
        }
        let counters = fast.gpu_profile_counters();
        assert!(counters["reused_output_pixels"] > 6 * 194 * 94);
        assert!(counters["unchanged_frames"] >= 6);
        assert_eq!(reference.gpu_profile_counters()["reused_output_pixels"], 0);
    }

    #[test]
    fn four_corners_match_full_redraw_with_spanning_overlays_and_seeks() {
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"corners",
            "width":321,"height":193,"duration_frames":10,"seed":0,"fonts":[],
            "background":[0.03,0.2,0.11,0.5],"output":{"dither":{"type":"ordered_bayer8"}},
            "fps":{"numerator":30,"denominator":1},"layers":[]});
        for (id, x, y, w, h) in [
            ("nw", 1, 2, 15, 9),
            ("ne", 285, 2, 25, 12),
            ("sw", 1, 170, 19, 16),
            ("se", 285, 170, 13, 22),
        ] {
            doc["layers"].as_array_mut().unwrap().push(json!({"id":id,
                "content":{"type":"rect","width":w,"height":h},"transform":{"y":y},
                "color":[0.7,0.2,0.3,0.66],"animations":[{"property":"x","keyframes":[
                {"frame":0,"value":x},{"frame":9,"value":x+13}]}]}));
        }
        let parse =
            |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
        let make = || {
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap()
        };
        let (mut fast, mut full) = (make(), make());
        for pass in 0..3 {
            if pass > 0 {
                // First join only the top windows, then bridge the left edge.
                let (w, h) = if pass == 1 { (320, 15) } else { (11, 191) };
                doc["layers"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id":format!("bridge{pass}"),
                    "content":{"type":"rect","width":w,"height":h},"color":[0.2,0.3,0.8,0.23]}));
            }
            let scene = parse(&doc);
            let mut reference = doc.clone();
            reference["layers"][0]["effects"] = json!([{"type":"blur","sigma":0.0}]);
            let reference = parse(&reference);
            for (i, f) in [0, 1, 9, 2, 2, 8, 0].into_iter().enumerate() {
                let before = fast.gpu_profile_counters()["reused_output_pixels"];
                let a = fast.render(&scene, f).unwrap();
                let kept = fast.gpu_profile_counters()["reused_output_pixels"] - before;
                let b = full.render(&reference, f).unwrap();
                assert!(a.rgba == b.rgba, "pass {pass} frame {f}");
                if pass == 0 && i == 1 {
                    assert!(kept > 59000, "retained {kept}");
                }
            }
        }
    }

    #[test]
    fn separated_damage_retains_middle_and_matches_full_redraw() {
        // Odd, unequally sized windows exercise both workgroup tails.
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"two windows","width":321,"height":193,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,"seed":0,"background":[0.13,0.2,0.3,0.5],"fonts":[],
        "output":{"dither":{"type":"ordered_bayer8"}},
        "layers":[
            {"id":"left","content":{"type":"rect","width":19,"height":13},"color":[0.8,0.2,0.3,0.75],
            "transform":{"y":3.25},"animations":[{"property":"x","keyframes":[{"frame":0,"value":-5},{"frame":9,"value":12}]}]},
            {"id":"middle","content":{"type":"rect","width":128,"height":80},"transform":{"x":80.25,"y":60.5},"color":[0.1,0.7,0.2,0.5]},
            {"id":"right","content":{"type":"circle","radius":12.5},"color":[0.2,0.1,0.75,0.8],
            "transform":{"x":301.5},"animations":[{"property":"y","keyframes":[{"frame":0,"value":170},{"frame":9,"value":186}]}]},
            {"id":"film","content":{"type":"rect","width":23,"height":16},"transform":{"x":7.2,"y":9.3},"color":[0.7,0.4,0.6,0.23]}
        ]});
        let parse =
            |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
        let make = || {
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap()
        };
        let (mut fast, mut reference) = (make(), make());
        for pass in 0..3 {
            if pass == 1 {
                // One stationary layer crossing both windows forces a union.
                doc["layers"][3]["content"] = json!({"type":"rect","width":320,"height":190});
            } else if pass == 2 {
                doc["layers"].as_array_mut().unwrap().pop();
                doc["layers"][0]["effects"] = json!([{"type":"blur","sigma":1.5}]);
            }
            let scene = parse(&doc);
            let mut slow = doc.clone();
            slow["layers"][1]["effects"] = json!([{"type":"blur","sigma":0.0}]);
            let slow = parse(&slow);
            for (n, f) in [0, 1, 5, 9, 0, 0, 7].into_iter().enumerate() {
                let before = fast.gpu_profile_counters()["reused_output_pixels"];
                let image = fast.render(&scene, f).unwrap();
                let kept = fast.gpu_profile_counters()["reused_output_pixels"] - before;
                let full = reference.render(&slow, f).unwrap();
                assert!(image.rgba == full.rgba, "pass {pass} frame {f}");
                if n == 1 {
                    if pass == 1 {
                        assert!(kept < 20000, "union retained {kept}");
                    } else {
                        assert!(kept > 56000, "split retained {kept}");
                    }
                }
            }
        }
    }

    #[test]
    fn retained_root_matches_fresh_paint_after_occlusion_edits_and_seeks() {
        let mut doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"damage","width":147,"height":89,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,"seed":0,"background":[0.1,0.2,0.3,0.5],"fonts":[],
        "layers":[
            {"id":"dot","content":{"type":"circle","radius":5},"transform":{"x":21,"y":22},"color":[0.1,0.7,0.2,1]},
            {"id":"cover","content":{"type":"rect","width":45,"height":50},"color":[0.8,0.2,0.3,1],
             "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":9,"value":170}]}]},
            {"id":"glass","content":{"type":"rect","width":60,"height":25},"transform":{"x":25.2,"y":20.5},"color":[0.5,0.7,0.2,0.5]},
            {"id":"corner","content":{"type":"circle","radius":3.5},"transform":{"x":140,"y":80},"color":[0.9,0.2,0.6,0.5]}
        ]});
        let parse =
            |v: &Value| rve_scene::parse_scene_bytes(&serde_json::to_vec(v).unwrap()).unwrap();
        let make = || {
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap()
        };
        let (mut fast, mut reference) = (make(), make());
        for step in 0..7 {
            match step {
                1 => doc["layers"][1]["color"][3] = json!(0.4),
                2 => doc["layers"].as_array_mut().unwrap().swap(1, 2),
                3 => {
                    doc["layers"].as_array_mut().unwrap().remove(2);
                }
                4 => doc["background"][1] = json!(0.55),
                5 => doc["output"] = json!({"dither":{"type":"ordered_bayer8"}}),
                6 => {
                    doc.as_object_mut().unwrap().remove("output");
                }
                _ => {}
            }
            let scene = parse(&doc);
            // A zero-radius blur forces the uncached reference and preserves the paint.
            let mut slow = doc.clone();
            slow["layers"][0]["effects"] = json!([{"type":"blur","sigma":0.0}]);
            let slow = parse(&slow);
            for (draw, f) in [0, 0, 1, 3, 9, 4, 0].into_iter().enumerate() {
                let before = fast.gpu_profile_counters()["reused_output_pixels"];
                let actual = fast.render(&scene, f).unwrap();
                // Toggling Bayer output invalidates even an otherwise identical frame.
                if step >= 5 && draw == 0 {
                    assert_eq!(fast.gpu_profile_counters()["reused_output_pixels"], before);
                } else if draw == 1 {
                    assert_eq!(
                        fast.gpu_profile_counters()["reused_output_pixels"] - before,
                        147 * 89
                    );
                }
                let expected = reference.render(&slow, f).unwrap();
                assert!(actual.rgba == expected.rgba, "edit {step} frame {f}");
            }
        }
        let c = fast.gpu.as_ref().unwrap().profile_counters();
        assert!(c["culled_layers"] > 0 && c["unchanged_frames"] > 0);
        assert!(c["retained_pixels"] > c["unchanged_frames"] * 147 * 89);
        assert!(c["reused_output_pixels"] > 7 * 147 * 89);
        // Retain pixels only between samples, never from a completed exposure.
        doc["output"] = json!({"temporal":{"type":"motion_blur","samples":8,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
        let moving = parse(&doc);
        let mut forced = doc.clone();
        forced["layers"][0]["effects"] = json!([{"type":"blur","sigma":0.0}]);
        let forced = parse(&forced);
        let retained = fast.gpu_profile_counters()["retained_pixels"];
        for n in [1, 2, 8, 1] {
            assert_eq!(
                fast.render(&moving, n).unwrap(),
                reference.render(&forced, n).unwrap()
            );
        }
        assert!(fast.gpu_profile_counters()["retained_pixels"] > retained);
        assert_eq!(
            fast.gpu_profile_counters()["reused_output_pixels"],
            c["reused_output_pixels"]
        );
        doc.as_object_mut().unwrap().remove("output");
        // Exercise both slots, recycling without a consumer, and out-of-order reads.
        let scene = parse(&doc);
        let mut tickets = vec![];
        for n in [0, 2, 3, 9, 4] {
            let prepared = fast.prepare_frame(&scene, n).unwrap();
            tickets.push((n, fast.submit_prepared(&scene, &prepared).unwrap()));
        }
        drop(tickets.pop());
        for (n, ticket) in tickets.into_iter().rev() {
            let expected = reference.render(&scene, n).unwrap();
            assert_eq!(ticket.wait().unwrap(), expected);
        }
        assert_eq!(fast.gpu_profile_counters()["async_maps"], 5);
        assert!(fast.gpu_profile_counters()["pipelined_submissions"] >= 4);
        assert_eq!(
            fast.render(&scene, 6).unwrap(),
            reference.render(&scene, 6).unwrap()
        );
    }
}
