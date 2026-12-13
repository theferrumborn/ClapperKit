// Reuse the existing filter scratch only while the full root is flat artwork.
use super::*;

impl GpuRenderer {
    pub(super) fn backdrop_candidate(
        &self,
        prepared: &crate::PreparedFrame<'_>,
        evaluated: &EvaluatedVisual<'_, FrameSample>,
        path: &str,
    ) -> Result<Option<(usize, blake3::Hash)>, RenderError> {
        let target = self.resources.as_ref().unwrap();
        let layers = &evaluated.layers;
        // The flat page has its own scratch B. The parent exposure sum lives
        // in a separate allocation, and we hash actual sampled contours below.
        let page = self.pool_flat_children && path != "root";
        // One full-canvas gradient can cost more than several small flat shapes.
        let gradient_base = layers.first().is_some_and(|item| {
            item.layer.gradient.is_some()
                && matches!(item.layer.content, Content::Rect {width,height,..}
                    if width >= f64::from(target.width) && height >= f64::from(target.height))
        });
        let minimum = if page || gradient_base { 1 } else { 4 };
        if (!page && path != "root")
            || target.compact
            || target.strict_output
            || (!page && prepared.is_temporal())
            || layers.len() < minimum
            || !layers
                .iter()
                .all(|item| text_rows::scratch_free(item.layer))
        {
            return Ok(None);
        }
        let mut count = layers.iter().take_while(|item| {
            let l = item.layer;
            coverage_batch::eligible(l) && l.animations.is_empty() && l.motion_path.is_none() && l.rig_attachment.is_none()
                && l.rig_playback.is_none() && l.timeline.is_none() && l.geometry.is_none()
                && l.audio_driver.is_none() && l.depth.is_none()
                && (page || !matches!(&l.content, Content::Vector { shape } if shape.reveal.is_some() || shape.morph.is_some()))
        }).count();
        // Do not split a same-paint batch when the first moving object changes.
        while count > 0
            && count < layers.len()
            // Text never shares the vector coverage pass, even with identical ink.
            && coverage_batch::eligible(layers[count].layer)
            && layers[count].layer.gradient.is_none()
            && layers[count - 1].layer.gradient.is_none()
            && layers[count - 1].layer.color == layers[count].layer.color
        {
            count -= 1;
        }
        if count < minimum
            || (page
                && (count == layers.len()
                    || !matches!(layers[count].layer.content, Content::Text { .. })))
        {
            return Ok(None);
        }
        let mut hash = blake3::Hasher::new();
        for c in evaluated.visual.background {
            hash.update(&c.to_le_bytes());
        }
        for item in &layers[..count] {
            let layer = item.layer;
            let key = crate::scoped_layer_key(path, &layer.id);
            let p = prepared.placement(self.sample_index, &key)?;
            if p.is_empty() {
                return Ok(None);
            }
            for c in layer.color {
                hash.update(&c.to_le_bytes());
            }
            coverage_batch::hash_gradient(&mut hash, layer)?;
            hash.update(&p.transform.opacity.to_le_bytes());
            let a = p.affine;
            for n in [a.a, a.b, a.c, a.d, a.x, a.y] {
                hash.update(&n.to_le_bytes());
            }
            match &layer.content {
                Content::Rect {
                    width,
                    height,
                    radius,
                } => {
                    hash.update(b"R");
                    for n in [width, height, radius] {
                        hash.update(&n.to_le_bytes());
                    }
                }
                Content::Circle { radius } => {
                    hash.update(b"C");
                    hash.update(&radius.to_le_bytes());
                }
                Content::Vector { .. } => {
                    // Hash the exact normalized device contours consumed by Vello.
                    let v = prepared.vector(self.sample_index, &key)?;
                    let Some(fills) = &v.gpu_fills else {
                        return Ok(None);
                    };
                    hash.update(b"V");
                    hash.update(&fills.len().to_le_bytes());
                    for fill in fills {
                        hash.update(&fill.contours.len().to_le_bytes());
                        for contour in &fill.contours {
                            hash.update(&contour.len().to_le_bytes());
                            for (x, y) in contour {
                                hash.update(&x.to_le_bytes());
                                hash.update(&y.to_le_bytes());
                            }
                        }
                    }
                }
                _ => return Ok(None),
            }
        }
        Ok(Some((count, hash.finalize())))
    }

    pub(super) fn copy_backdrop(&mut self, key: blake3::Hash, restore: bool) {
        let target = self.resources.as_mut().unwrap();
        let mut pending = self.pending_encoder.borrow_mut();
        let encoder = pending.get_or_insert_with(|| {
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("rve-backdrop"),
                })
        });
        // Copy all four linear f32 channels without a readback or quantization.
        let (src, dst) = if restore {
            (&target.scratch_b, &target.accumulator)
        } else {
            (&target.accumulator, &target.scratch_b)
        };
        encoder.copy_buffer_to_buffer(
            src,
            0,
            dst,
            0,
            u64::from(target.width) * u64::from(target.height) * 16,
        );
        target.backdrop_key = Some(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, RendererInputs};
    use serde_json::json;

    #[test]
    fn backdrop_tracks_edits_seeks_and_scratch_reuse() {
        let mut doc = json!({
        "schema_version":rve_scene::SCHEMA_VERSION,"name":"backdrop","width":97,"height":47,
        "fps":{"numerator":30,"denominator":1},"duration_frames":3,"seed":1,
        "background":[0.1,0.2,0.3,0.5],"fonts":[],"layers":[
          {"id":"wall","color":[0.3,0.5,0.8,0.6],"content":{"type":"rect","width":75,"height":22}},
          {"id":"arch","color":[0.7,0.3,0.8,0.6],"content":{"type":"circle","radius":13},"transform":{"x":12.3,"y":9}},
          {"id":"sign","color":[0.6,0.5,0.8,0.6],"content":{"type":"vector","shape":{"fill":true,"source":{"type":"inline","path":{"commands":[{"type":"move","to":[61,5]},{"type":"line","to":[78,19]},{"type":"line","to":[59,21]},{"type":"close"}]}}}}},
          {"id":"lamp","color":[0.8,0.7,0.1,0.6],"content":{"type":"circle","radius":6},"transform":{"x":31,"y":15}},
          {"id":"walker","color":[0.9,0.4,0.5,1],"content":{"type":"circle","radius":8},"transform":{"y":15},
           "animations":[{"property":"x","keyframes":[{"frame":0,"value":10},{"frame":2,"value":72}]}]}
        ]});
        let parse = |doc: &serde_json::Value| {
            rve_scene::parse_scene_bytes(&serde_json::to_vec(doc).unwrap()).unwrap()
        };
        let scene = parse(&doc);
        let make =
            || Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let mut renderer = make();
        let mut reference = make();
        for edit in 0..=6 {
            match edit {
                1 => doc["layers"][0]["color"][1] = json!(0.9),
                2 => {
                    doc["layers"][2]["content"]["shape"]["source"]["path"]["commands"][0]["to"][0] =
                        json!(40)
                }
                3 => doc["layers"][3]["transform"]["x"] = json!(50),
                4 => doc["background"][2] = json!(0.9),
                5 => doc["layers"].as_array_mut().unwrap().swap(0, 1),
                6 => {
                    // A blur writes the very same scratch allocation between two identical scenes.
                    let mut filtered = doc.clone();
                    filtered["layers"][4]["effects"] = json!([{"type":"blur","sigma":2.0}]);
                    renderer.render(&parse(&filtered), 0).unwrap();
                }
                _ => {}
            }
            let current = parse(&doc);
            let mut uncached = doc.clone();
            uncached["layers"][4]["effects"] = json!([{"type":"blur","sigma":0.0}]);
            let uncached = parse(&uncached);
            for frame in [0, 2, 1] {
                let actual = renderer.render(&current, frame).unwrap();
                let expected = reference.render(&uncached, frame).unwrap();
                assert!(actual.rgba == expected.rgba, "edit {edit} frame {frame}");
            }
        }
        let counters = renderer.gpu.as_ref().unwrap().profile_counters();
        assert_eq!(counters["backdrop_stores"], 7);
        assert_eq!(counters["backdrop_hits"], 14);
        assert_eq!(counters["backdrop_layers_reused"], 56);
    }
}
