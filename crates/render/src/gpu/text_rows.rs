// Cache transparent shaped layers, never their final blend with the background.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Strip {
    id: blake3::Hash,
    top: u32,
    bottom: u32,
}

pub(super) fn scratch_free(layer: &Layer) -> bool {
    coverage_batch::eligible(layer)
        || (matches!(layer.content, Content::Text { .. })
            && layer.gradient.is_none()
            && layer.effects.is_empty()
            && layer.mask.is_none()
            && layer.backdrop.is_none()
            && layer.sampling.is_none())
}

impl GpuRenderer {
    pub(super) fn prepare_text_rows(
        &mut self,
        evaluated: &EvaluatedVisual<'_, FrameSample>,
        path: &str,
    ) {
        let target = self.resources.as_mut().unwrap();
        // A filter, a mask or a non-flat pass may overwrite scratch A.
        if self.pool_flat_children && path != "root" {
            return;
        }
        if path == "root"
            && !target.compact
            && !target.strict_output
            // Exposure has a separate plane. Held children can own scratch A.
            && self.held_children.is_empty()
            && evaluated
                .layers
                .iter()
                .any(|item| item.layer.karaoke.is_some() || item.layer.text_motion.is_some())
            && evaluated.layers.iter().all(|item| scratch_free(item.layer))
        {
            target.text_rows.get_or_insert_with(Vec::new);
        } else {
            target.text_rows = None;
        }
    }

    pub(super) fn text_row_key(
        &self,
        prepared: &crate::PreparedFrame<'_>,
        value: &Evaluated<'_>,
        key: &str,
    ) -> Option<blake3::Hash> {
        self.resources.as_ref()?.text_rows.as_ref()?;
        if value.layer.text_layout.is_some() {
            return None;
        }
        // The prepared digest includes font masks, ordered cluster placements and
        // resolved cue colors. Include the final owner matrix for camera and rig edits.
        let mut hash = blake3::Hasher::new();
        hash.update(prepared.text_digest(self.sample_index, key)?.as_bytes());
        let a = value.affine;
        for n in [a.a, a.b, a.c, a.d, a.x, a.y] {
            hash.update(&n.to_le_bytes());
        }
        Some(hash.finalize())
    }

    pub(super) fn blend_text_row(
        &mut self,
        id: blake3::Hash,
        visual: VisualView<'_>,
        value: &Evaluated<'_>,
        damage: Option<vello::kurbo::Rect>,
    ) -> Result<bool, RenderError> {
        let Some(strip) = self
            .resources
            .as_ref()
            .unwrap()
            .text_rows
            .as_ref()
            .and_then(|rows| rows.iter().find(|s| s.id == id))
            .copied()
        else {
            return Ok(false);
        };
        // Other rows can belong to unrelated titles. Only write inside the
        // restored destination so translucent glyphs never accumulate twice.
        let rows = vello::kurbo::Rect::new(
            0.,
            strip.top.into(),
            visual.width.into(),
            strip.bottom.into(),
        );
        let region = damage.map_or(rows, |dirty| rows.intersect(dirty));
        if !region.is_zero_area() {
            let (w, h) = (region.width() as u32, region.height() as u32);
            let mut params = Parameters::content(visual, value, false, (1, 1))?;
            params.coverage_region(region.x0 as u32, region.y0 as u32, w, h, [0, 0]);
            let target = self.resources.as_ref().unwrap();
            let bindings = self.paint_bindings(
                target,
                self.current_asset_buffer(),
                &target.scratch_b,
                PaintRoute::SavedText,
            );
            self.dispatch_bindings_size("composite_region", &params, &bindings, w, h)?;
            self.profile.direct_text_pixels += u64::from(w) * u64::from(h);
        }
        self.profile.text_row_hits += 1;
        Ok(true)
    }

    pub(super) fn store_text_row(&mut self, id: blake3::Hash, top: u32, bottom: u32) {
        let strip = Strip { id, top, bottom };
        let rows = self.resources.as_mut().unwrap().text_rows.as_mut().unwrap();
        // Overlapping strips share physical rows. Invalidate the entire old span.
        rows.retain(|s| s.bottom <= top || s.top >= bottom);
        if rows.len() == 128 {
            rows.remove(0);
        }
        rows.push(strip);
        self.profile.text_row_stores += 1;
        let target = self.resources.as_ref().unwrap();
        let mut pending = self.pending_encoder.borrow_mut();
        let encoder = pending.get_or_insert_with(|| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("rve-text-strip"),
                })
        });
        let stride = u64::from(target.width) * 16;
        let offset = stride * u64::from(strip.top);
        encoder.copy_buffer_to_buffer(
            &target.layer,
            offset,
            &target.scratch_a,
            offset,
            stride * u64::from(strip.bottom - strip.top),
        );
    }
}

// Child surfaces are retained only through one exposure. Reuse is safe when
// every active child has the same extent and no other pass needs scratch A.
pub(super) fn flat_children(prepared: &crate::PreparedFrame<'_>) -> bool {
    let mut size = None;
    for tree in prepared.trees() {
        for item in &tree.layers {
            if !matches!(item.layer.content, Content::Composition { .. })
                || item.layer.mask.is_some()
                || !item.layer.effects.is_empty()
                || item.layer.backdrop.is_some()
            {
                return false;
            }
            let Some(child) = item.child.as_deref() else {
                continue;
            };
            let extent = (child.visual.width, child.visual.height);
            if size.is_some_and(|old| old != extent)
                || child.visual.pixel_canvas.is_some()
                || !child.layers.iter().all(|entry| {
                    let l = entry.layer;
                    scratch_free(l)
                        && l.karaoke.is_none()
                        && l.text_motion.is_none()
                        && l.text_layout.is_none()
                })
            {
                return false;
            }
            size = Some(extent);
        }
    }
    size.is_some()
}

impl GpuRenderer {
    // The prepared frame retains every glyph Arc for the entire lifetime of
    // this cache. Store neutral coverage only, never animated opacity or tint.
    pub(super) fn blend_flat_text(
        &mut self,
        prepared: &crate::PreparedFrame<'_>,
        visual: VisualView<'_>,
        value: &Evaluated<'_>,
        key: &str,
    ) -> Result<bool, RenderError> {
        let a = value.affine;
        if !self.pool_flat_children
            || !matches!(value.layer.content, Content::Text { .. })
            || a.a != 1.
            || a.b != 0.
            || a.c != 0.
            || a.d != 1.
            || a.x.abs() > 65536.
            || a.y.abs() > 65536.
        {
            return Ok(false);
        }
        let glyphs = prepared.legacy_text(self.sample_index, key)?;
        let mut hash = blake3::Hasher::new();
        hash.update(&(std::sync::Arc::as_ptr(&glyphs) as usize).to_le_bytes());
        hash.update(&a.x.to_le_bytes());
        hash.update(&a.y.to_le_bytes());
        let id = hash.finalize();
        let (mut top, mut bottom) = (visual.height, 0);
        for glyph in glyphs.iter().filter(|g| g.width > 0 && g.height > 0) {
            let (_, y, _, end) =
                crate::glyph_coverage_bounds(glyph, a, visual.width, visual.height);
            top = top.min(y.saturating_sub(2));
            bottom = bottom.max(end.saturating_add(2).min(visual.height));
        }
        if top >= bottom {
            return Ok(true);
        }
        let mut params = Parameters::content(visual, value, false, (1, 1))?;
        params.coverage_region(0, top, visual.width, bottom - top, [0, top]);
        let rows = self
            .resources
            .as_mut()
            .unwrap()
            .text_rows
            .get_or_insert_with(Vec::new);
        let entry = if rows.iter().any(|s| s.id == id) {
            self.profile.text_row_hits += 1;
            "blend_saved_text"
        } else {
            rows.retain(|s| s.bottom <= top || s.top >= bottom);
            if rows.len() == 128 {
                rows.remove(0);
            }
            rows.push(Strip { id, top, bottom });
            self.profile.text_row_stores += 1;
            self.raster_coverage(prepared, visual, &value.layer.content, a, key)?;
            "blend_save_text"
        };
        self.profile.text_pixels_skipped +=
            u64::from(visual.width) * u64::from(visual.height - (bottom - top));
        self.dispatch_region(entry, &params, visual.width, bottom - top)?;
        Ok(true)
    }
}
