// Compare adjacent shutter samples inside one immutable prepared frame.
// No cross-frame state or additional device storage is needed.
use super::*;

pub(super) fn same_draw(
    prepared: &crate::PreparedFrame<'_>,
    index: usize,
    before: &EvaluatedVisual<'_, FrameSample>,
    after: &EvaluatedVisual<'_, FrameSample>,
    path: &str,
) -> bool {
    if before.scope != after.scope
        || after.visual.pixel_canvas.is_some()
        || before.layers.len() != after.layers.len()
    {
        return false;
    }
    for (left, right) in before.layers.iter().zip(&after.layers) {
        let l = right.layer;
        // Identity and order include cuts, visibility and depth exchanges.
        // Gradient stops and Gaussian parameters belong to this immutable
        // layer. Neither samples a clock independently of the source.
        if !std::ptr::eq(left.layer, l)
            || l.mask.is_some()
            || !(l.effects.is_empty()
                || matches!(l.effects.as_slice(),
                    [Effect::Blur { sigma } | Effect::Glow { sigma, .. }] if *sigma > 0.))
            || l.backdrop.is_some()
            || l.geometry.is_some()
            || l.sampling.is_some()
            || l.audio_driver.is_some()
        {
            return false;
        }
        let key = crate::scoped_layer_key(path, &l.id);
        match &l.content {
            Content::Circle { .. } | Content::Rect { .. } | Content::Composition { .. } => {}
            Content::Text { .. } => {
                // Cue changes and local cluster motion can both occur inside
                // one exposure even when the owner transform is held.
                if l.text_motion.is_some() || l.karaoke.is_some() || l.text_layout.is_some() {
                    let Some(plan) = prepared.text_digest(index, &key) else {
                        return false;
                    };
                    if prepared.text_digest(index - 1, &key) != Some(plan) {
                        return false;
                    }
                }
            }
            Content::Vector { shape } => {
                // Held keys may still have a morph track. Compare the prepared
                // fill rules and exact contour coordinates, never just key times.
                if shape.morph.is_some() || shape.reveal.is_some() {
                    let Some(digest) = prepared.geometry_digest(index, &key) else {
                        return false;
                    };
                    if Some(digest) != prepared.geometry_digest(index - 1, &key) {
                        return false;
                    }
                }
            }
            _ => return false,
        }
        // Placement includes the sampled camera, rig, motion path and opacity.
        let Some(pose) = prepared.placement_digest(index, &key) else {
            return false;
        };
        if Some(pose) != prepared.placement_digest(index - 1, &key) {
            return false;
        }
        if prepared.layer_is_empty(index, &key) {
            continue;
        }
        match (&left.child, &right.child) {
            (Some(a), Some(b)) if same_draw(prepared, index, a, b, &key) => {}
            (None, None) if !matches!(l.content, Content::Composition { .. }) => {}
            _ => return false,
        }
    }
    true
}

// Slots borrow the root's idle scratch buffers for one exposure only.
pub(super) struct Snapshot {
    pub key: String,
    pub buffer: wgpu::Buffer,
    pub window: Option<[u32; 4]>,
    pub ready: bool,
}

// Bound every shader lookup over the entire exposure, in child texels.
// Use the same rounded inverse as paint, including rotated and reflected axes.
fn visible_window(
    prepared: &crate::PreparedFrame<'_>,
    samples: &[&EvaluatedVisual<'_, FrameSample>],
    key: &str,
    size: [u32; 2],
    capacity: u64,
) -> Option<[u32; 4]> {
    let mut lo = size;
    let mut hi = [0u32; 2];
    for (i, sample) in samples.iter().enumerate() {
        if prepared
            .raster(i, key)
            .is_some_and(|r| r.strict.is_some() || r.indexed.is_some())
        {
            return None;
        }
        let affine = prepared.placement(i, key).ok()?.affine;
        if affine.determinant().abs() < f64::MIN_POSITIVE {
            return None;
        }
        let inv = inverse(affine).ok()?.map(f64::from);
        for axis in 0..2 {
            let x = inv[axis] * f64::from(sample.visual.width);
            let y = inv[axis + 2] * f64::from(sample.visual.height);
            let t = inv[axis + 4];
            let magnitude = x.abs() + y.abs() + t.abs();
            if magnitude > f64::from(f32::MAX) / 2. {
                return None;
            }
            // Include bilinear neighbors, edge clamps and f32 multiply/add error
            // even when translation nearly cancels the two products.
            let pad = 2. + 8. * f64::from(f32::EPSILON) * magnitude;
            let first = (t + x.min(0.) + y.min(0.) - pad).floor() as u32;
            let end = (t + x.max(0.) + y.max(0.) + pad).ceil() as u32;
            lo[axis] = lo[axis].min(first.min(size[axis] - 1));
            hi[axis] = hi[axis].max(end.clamp(1, size[axis]));
        }
    }
    let [w, h] = [hi[0] - lo[0], hi[1] - lo[1]];
    (u64::from(w) * u64::from(h) * 16 <= capacity).then_some([lo[0], lo[1], w, h])
}

impl GpuRenderer {
    pub(super) fn paint_scratch<'a>(
        &'a self,
        scratch: &'a wgpu::Buffer,
        asset: &wgpu::Buffer,
    ) -> &'a wgpu::Buffer {
        if scratch == asset {
            &self
                .temporal
                .as_ref()
                .expect("held child requires temporal plane")
                .buffer
        } else {
            scratch
        }
    }

    pub(super) fn plan_held_children(&mut self, prepared: &crate::PreparedFrame<'_>) {
        let trees = prepared.trees();
        // Plain captions and flat overlays also leave both planes untouched.
        // Shaped text can run extra paint passes, so keep it on the full path.
        if trees.len() < 2
            || !trees[0].layers.iter().any(|item| item.child.is_some())
            || trees.iter().any(|t| {
                t.layers.iter().any(|item| {
                    let l = item.layer;
                    if matches!(l.content, Content::Composition { .. }) {
                        l.mask.is_some() || !l.effects.is_empty() || l.backdrop.is_some()
                    } else {
                        !text_rows::scratch_free(l)
                            || l.text_motion.is_some()
                            || l.karaoke.is_some()
                            || l.text_layout.is_some()
                    }
                })
            })
            || same_draw(prepared, 1, &trees[0], &trees[1], "root")
        {
            return;
        }
        let roots = trees.iter().collect::<Vec<_>>();
        let target = self.resources.as_ref().unwrap();
        select(
            prepared,
            &roots,
            "root",
            &[&target.scratch_a, &target.scratch_b],
            &mut self.held_children,
        );
    }

    pub(super) fn save_held_child(&mut self, key: &str, target: &Resources) {
        let Some(slot) = self.held_children.iter_mut().find(|s| s.key == key) else {
            return;
        };
        let mut pending = self.pending_encoder.borrow_mut();
        let encoder = pending.get_or_insert_with(|| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("rve-held-child"),
                })
        });
        let [x, y, w, h] = slot.window.unwrap_or([0, 0, target.width, target.height]);
        // Full rows form one contiguous device copy. Narrow strips keep the
        // original source stride but pack the destination without padding.
        let stride = u64::from(target.width) * 16;
        let row = u64::from(w) * 16;
        let start = u64::from(y) * stride + u64::from(x) * 16;
        if w == target.width {
            encoder.copy_buffer_to_buffer(
                &target.accumulator,
                start,
                &slot.buffer,
                0,
                row * u64::from(h),
            );
        } else {
            for i in 0..u64::from(h) {
                encoder.copy_buffer_to_buffer(
                    &target.accumulator,
                    start + i * stride,
                    &slot.buffer,
                    i * row,
                    row,
                );
            }
        }
        slot.ready = true;
    }
}

fn select(
    prepared: &crate::PreparedFrame<'_>,
    samples: &[&EvaluatedVisual<'_, FrameSample>],
    path: &str,
    slots: &[&wgpu::Buffer; 2],
    out: &mut Vec<Snapshot>,
) {
    for (pos, item) in samples[0].layers.iter().enumerate() {
        if out.len() == slots.len() {
            return;
        }
        let Some(child) = item.child.as_deref() else {
            continue;
        };
        // Match occurrences by position and identity, including nested retiming.
        let Some(children) = samples
            .iter()
            .map(|s| {
                let other = s.layers.get(pos)?;
                if !std::ptr::eq(item.layer, other.layer) {
                    return None;
                }
                other.child.as_deref()
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let key = crate::scoped_layer_key(path, &item.layer.id);
        let buffer = slots[out.len()];
        let bytes = u64::from(child.visual.width) * u64::from(child.visual.height) * 16;
        let window = if bytes > buffer.size() {
            visible_window(
                prepared,
                samples,
                &key,
                [child.visual.width, child.visual.height],
                buffer.size(),
            )
        } else {
            None
        };
        if (bytes <= buffer.size() || window.is_some())
            && children
                .windows(2)
                .enumerate()
                .all(|(i, pair)| same_draw(prepared, i + 1, pair[0], pair[1], &key))
        {
            out.push(Snapshot {
                key,
                window,
                buffer: buffer.clone(),
                ready: false,
            });
        } else {
            select(prepared, &children, &key, slots, out);
        }
    }
}
