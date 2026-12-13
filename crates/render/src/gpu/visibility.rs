// Resolve the foreground first into the idle root layer. Its actual coverage
// gates the lower paint without changing either compositing boundary.
use super::*;

impl GpuRenderer {
    pub(super) fn draw_child_target(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        child: &EvaluatedVisual<'_, FrameSample>,
        key: &str,
    ) -> Result<(Resources, Result<(), RenderError>), RenderError> {
        self.flush_pending_encoder();
        let target = if let Some(target) = self.spare_child.take() {
            self.profile.child_pool_hits += 1;
            target
        } else {
            let target = self.create_resources(child.visual.width, child.visual.height)?;
            #[cfg(test)]
            {
                self.child_target_allocations += 1;
            }
            self.live_target_bytes += target.owned_bytes;
            target
        };
        let parent = self.resources.replace(target).unwrap();
        let rendered = self.render_visual(renderer, scene, prepared, child, key);
        self.flush_pending_encoder();
        let target = self.resources.replace(parent).unwrap();
        Ok((target, rendered))
    }

    pub(super) fn try_visible_pages(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &crate::PreparedFrame<'_>,
        visual: VisualView<'_>,
        layers: [&rve_scene::EvaluatedLayer<'_, FrameSample>; 2],
    ) -> Result<bool, RenderError> {
        #[cfg(test)]
        if self.disable_visibility_pairs {
            return Ok(false);
        }
        let [Some(back), Some(front)] = layers.map(|l| l.child.as_deref()) else {
            return Ok(false);
        };
        let size = (back.visual.width, back.visual.height);
        if u64::from(size.0) * u64::from(size.1)
            > u64::from(visual.width) * u64::from(visual.height)
            || size != (front.visual.width, front.visual.height)
        {
            return Ok(false);
        }
        let keys = layers.map(|v| crate::scoped_layer_key("root", &v.layer.id));
        let mut params = [Parameters::new(1, 1), Parameters::new(1, 1)];
        let mut bounds = [[0.; 4]; 2];
        let mut both_translated = true;
        for i in 0..2 {
            let layer = layers[i].layer;
            let key = &keys[i];
            let pose = prepared.placement(self.sample_index, key)?;
            let raster = prepared.raster(self.sample_index, key);
            let a = pose.affine;
            if pose.is_empty()
                // A faded page cannot completely occlude anything.
                || (i == 1 && (pose.transform.opacity != 1.0 || layer.color[3] != 1.0))
                || layer.gradient.is_some()
                || a.determinant().abs() < f64::MIN_POSITIVE
                || raster.is_some_and(|r| {
                    r.strict.is_some() || r.indexed.is_some() || r.filter == RasterFilter::Nearest
                })
            {
                return Ok(false);
            }
            both_translated &= a.a == 1. && a.d == 1. && a.b == 0. && a.c == 0.;
            bounds[i] = [a.x, a.y, a.x + f64::from(size.0), a.y + f64::from(size.1)];
            let value = Evaluated {
                layer,
                transform: pose.transform,
                affine: a,
                mask: None,
                liquid: None,
                mask_liquid: None,
            };
            params[i] = Parameters::content(visual, &value, false, size)?;
        }
        // Disjoint slides already have a cheaper clipped dispatch. A full
        // viewport pass is useful when substantial overlap can be rejected.
        if both_translated {
            let [a, b] = bounds;
            let w = a[2].min(b[2]).min(visual.width as f64) - a[0].max(b[0]).max(0.);
            let h = a[3].min(b[3]).min(visual.height as f64) - a[1].max(b[1]).max(0.);
            if w.max(0.) * h.max(0.) < 0.125 * f64::from(visual.width) * f64::from(visual.height) {
                return Ok(false);
            }
        }
        for (i, child) in [(1, front), (0, back)] {
            let key = &keys[i];
            let entry = if i == 1 { "paint" } else { "visible_pages" };
            if let Some(held) = self.held_children.iter().find(|s| s.ready && s.key == *key) {
                debug_assert!(held.window.is_none());
                self.dispatch_with_asset(entry, &params[i], &held.buffer)?;
                self.profile.held_child_reuses += 1;
            } else {
                let (target, result) =
                    self.draw_child_target(renderer, scene, prepared, child, key)?;
                let painted = result.and_then(|()| {
                    self.save_held_child(key, &target);
                    self.dispatch_with_asset(entry, &params[i], &target.accumulator)
                });
                self.spare_child = Some(target);
                painted?;
            }
        }
        self.flush_pending_encoder();
        self.profile.visibility_pairs += 1;
        self.profile.fused_child_pixels += u64::from(visual.width) * u64::from(visual.height);
        Ok(true)
    }
}
