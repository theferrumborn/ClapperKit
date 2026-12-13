// Portable external-encoder path. The last layer is idle after final resolve.
use super::*;
use wgpu::util::DeviceExt;

pub(super) struct Converter {
    pipeline: wgpu::ComputePipeline,
    patch: wgpu::ComputePipeline,
    history: Option<Snapshot>,
    table: wgpu::Buffer,
    cells: wgpu::Buffer,
}

// Each ticket publishes to a distinct slot. A failed map leaves it empty so
// later changes cannot be applied to an older frame by mistake.
type Snapshot = Arc<std::sync::Mutex<Option<Arc<Vec<u8>>>>>;
pub(super) struct Update {
    cells: [u32; 4],
    previous: Option<Snapshot>,
    next: Option<Snapshot>,
}

impl Update {
    pub(super) fn bytes(&self) -> u64 {
        u64::from(self.cells[2]) * u64::from(self.cells[3]) * 24
    }

    pub(super) fn finish(self, src: &[u8], w: u32, h: u32) -> Result<Arc<Vec<u8>>, RenderError> {
        let frame = if let Some(previous) = self.previous {
            let mut frame = previous
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .ok_or_else(|| gpu_error("missing previous planar frame"))?;
            if !src.is_empty() {
                let [x, y, cols, rows] = self.cells.map(|n| n as usize);
                let (w, h) = (w as usize, h as usize);
                let dst = Arc::make_mut(&mut frame);
                let mut offset = 0;
                // Packed words can extend past the right edge. Copy only visible bytes.
                for (base, scale) in [(0, 1), (w * h, 2), (w * h * 5 / 4, 2)] {
                    let pitch = cols * 8 / scale;
                    let len = pitch.min((w - x * 8) / scale);
                    for row in 0..rows * 2 / scale {
                        let start = base + (y * 2 / scale + row) * (w / scale) + x * 8 / scale;
                        dst[start..start + len].copy_from_slice(&src[offset..offset + len]);
                        offset += pitch;
                    }
                }
            }
            frame
        } else {
            Arc::new(unpack(src, w, h))
        };
        if let Some(next) = self.next {
            *next.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame.clone());
        }
        Ok(frame)
    }
}

pub(super) const TABLE_BYTES: u64 = 256 * 256 * 4 + 16;

// Chroma samples span 2x2 pixels. A single packed store additionally owns
// four chroma samples, so dirty bounds must expand to whole 8x2 cells.
fn update_cells(w: u32, h: u32, region: Option<[u32; 4]>) -> ([u32; 4], u64) {
    let [x, y, width, height] = region.unwrap_or([0, 0, w, h]);
    let total = u64::from(w) * u64::from(h);
    if width == 0 || height == 0 {
        return ([0; 4], total);
    }
    let (left, top) = (x / 8, y / 2);
    let (right, bottom) = ((x + width).div_ceil(8), (y + height).div_ceil(2));
    let changed = u64::from((right * 8).min(w) - left * 8) * u64::from((bottom - top) * 2);
    ([left, top, right - left, bottom - top], total - changed)
}

pub(super) fn size(w: u32, h: u32) -> u64 {
    u64::from(w.next_multiple_of(8)) * u64::from(h) * 3 / 2
}

pub(super) fn unpack(mapped: &[u8], w: u32, h: u32) -> Vec<u8> {
    if w.is_multiple_of(8) {
        return mapped.to_vec();
    }
    let (w, h) = (w as usize, h as usize);
    let pitch = w.next_multiple_of(8);
    let (y, uv) = mapped.split_at(pitch * h);
    let mut out = Vec::with_capacity(w * h * 3 / 2);
    for row in y.chunks_exact(pitch) {
        out.extend_from_slice(&row[..w]);
    }
    for row in uv.chunks_exact(pitch / 2) {
        out.extend_from_slice(&row[..w / 2]);
    }
    out
}

impl Converter {
    fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bt709-planar"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("bt709.wgsl"), include_str!("planar.wgsl")).into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("bt709-planar"),
            layout: None,
            module: &module,
            entry_point: Some("planar_full"),
            compilation_options: Default::default(),
            cache: None,
        });
        let patch = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("bt709-planar-patch"),
            layout: None,
            module: &module,
            entry_point: Some("planar_patch"),
            compilation_options: Default::default(),
            cache: None,
        });
        let table = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("planar-transfer"),
            usage: wgpu::BufferUsages::STORAGE,
            contents: bytemuck::cast_slice(&crate::bt709_transfer_table()),
        });
        let cells = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("planar-cell-window"),
            size: 16,
            mapped_at_creation: false,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        Self {
            pipeline,
            patch,
            history: None,
            table,
            cells,
        }
    }
}

impl GpuRenderer {
    // Select a legal layout before sizing either readback slot.
    pub(super) fn reserve_planar(&mut self) -> bool {
        let target = self.resources.as_ref().unwrap();
        let (w, h) = (target.width, target.height);
        let bytes = size(w, h);
        if (w | h) & 1 != 0
            || bytes > target.layer.size()
            || bytes > target.readback_capacity
            || self.peak_owned_bytes.saturating_add(TABLE_BYTES) > MAX_OWNED_GPU_BYTES
        {
            return false;
        }
        self.peak_owned_bytes += TABLE_BYTES;
        true
    }

    pub(super) fn encode_planar(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<Update, RenderError> {
        let target = self.resources.as_ref().unwrap();
        let (w, h) = (target.width, target.height);
        // Only a retained root with a preceding video ticket can issue a delta.
        let region = target
            .resolve_region
            .filter(|_| self.planar.as_ref().is_some_and(|c| c.history.is_some()));
        // The packed readback ticket still describes one contiguous rectangle.
        let (cells, reused) = update_cells(w, h, region.map(|r| r.envelope()));
        self.profile.reused_planar_pixels += reused;
        if reused != 0 && cells[2] != 0 {
            self.admit_small_upload(16)?;
        }
        let converter = self
            .planar
            .get_or_insert_with(|| Converter::new(&self.device));
        let previous = converter.history.take().filter(|_| reused != 0);
        converter.history = target.history.is_some().then(Snapshot::default);
        let update = Update {
            cells,
            previous,
            next: converter.history.clone(),
        };
        if cells[2] != 0 {
            let pipeline = if reused != 0 {
                self.queue
                    .write_buffer(&converter.cells, 0, bytemuck::cast_slice(&cells));
                &converter.patch
            } else {
                &converter.pipeline
            };
            let entries = [
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&target.output_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: converter.table.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: target.layer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: converter.cells.as_entire_binding(),
                },
            ];
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("planar-export"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries[..if reused != 0 { 4 } else { 3 }],
            });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("planar-export"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bind, &[]);
                pass.dispatch_workgroups(cells[2].div_ceil(8), cells[3].div_ceil(8), 1);
            }
            encoder.copy_buffer_to_buffer(
                &target.layer,
                0,
                target.staging.as_ref().unwrap(),
                0,
                update.bytes(),
            );
        }
        self.profile.planar_readback_bytes += update.bytes();
        self.profile.planar_frames += 1;
        Ok(update)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, RendererInputs};
    use serde_json::json;

    #[test]
    fn dropped_delta_still_updates_shared_frame_without_mutating_held_bytes() {
        let doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"drop","width":130,"height":66,
            "fps":{"numerator":30,"denominator":1},"duration_frames":3,"seed":0,
            "background":[0,0,0,1],"fonts":[],"layers":[{"id":"moving","content":{"type":"rect","width":9,"height":7},
            "color":[1,1,1,1],"transform":{"x":1,"y":1},"animations":[{"property":"x","keyframes":[{"frame":0,"value":1},{"frame":2,"value":65}]}]}]});
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let submit = |r: &mut Renderer, i| {
            let p = r.prepare_frame(&scene, i).unwrap();
            let crate::VideoOutput::Yuv420(ticket) = r.submit_yuv420_prepared(&scene, &p).unwrap()
            else {
                panic!("missing YUV")
            };
            ticket
        };
        let first = submit(&mut renderer, 0).wait_shared().unwrap();
        let initial = renderer.gpu_profile_counters()["planar_readback_bytes"];
        assert_eq!(initial, size(130, 66));
        let repeated = submit(&mut renderer, 0).wait_shared().unwrap();
        assert!(Arc::ptr_eq(&first, &repeated));
        assert_eq!(
            renderer.gpu_profile_counters()["planar_readback_bytes"],
            initial
        );
        // The writer abandons the intermediate frame and requests the next one first.
        drop(submit(&mut renderer, 1));
        let last = submit(&mut renderer, 2).wait_shared().unwrap();
        assert!(renderer.gpu_profile_counters()["planar_readback_bytes"] < 2 * initial);
        assert_eq!(first[3 * 130 + 3], 235);
        assert_eq!(last[3 * 130 + 3], 16);
        assert_eq!(last[3 * 130 + 35], 16);
        assert_eq!(last[3 * 130 + 67], 235);
        renderer.gpu.as_mut().unwrap().planar = None;
        assert_eq!(last, submit(&mut renderer, 2).wait_shared().unwrap());
    }

    #[test]
    fn changed_cells_match_full_planar_after_odd_motion_seeks_and_rgba() {
        let mut doc = json!({"schema_version": rve_scene::SCHEMA_VERSION, "name":"cells",
            "width":130,"height":66,"fps":{"numerator":30,"denominator":1},
            "duration_frames":2,"seed":0,"background":[0.02,0.43,0.71,0.8],
            "fonts":[],"layers":[{"id":"moving","content":{"type":"rect","width":7,"height":5},
            "transform":{"x":1,"y":3},"color":[0.99,0.1,0.3,0.7]}]});
        let parse = |d: &serde_json::Value| {
            rve_scene::parse_scene_bytes(&serde_json::to_vec(d).unwrap()).unwrap()
        };
        let make = || {
            Renderer::new_with_inputs(&parse(&doc), RendererInputs::default(), Backend::Gpu)
                .unwrap()
        };
        let (mut fast, mut full) = (make(), make());
        let mut pending = Vec::new();
        for (i, (x, y)) in [
            (1, 3),
            (1, 3),
            (2, 4),
            (7, 5),
            (9, 6),
            (128, 65),
            (127, 64),
            (0, 0),
            (0, 0),
            (1, 1),
            (2, 1),
        ]
        .into_iter()
        .enumerate()
        {
            doc["layers"][0]["transform"] = json!({"x":x,"y":y});
            if i == 7 {
                doc["output"] = json!({"dither":{"type":"ordered_bayer8"}});
            }
            let scene = parse(&doc);
            // A full reference always executes conversion, even when sRGB is retained.
            full.gpu.as_mut().unwrap().planar = None;
            if i == 8 {
                fast.render(&scene, 0).unwrap();
            }
            let previous = fast.gpu_profile_counters()["reused_planar_pixels"];
            let submit = |renderer: &mut Renderer| {
                let p = renderer.prepare_frame(&scene, 0).unwrap();
                let crate::VideoOutput::Yuv420(ticket) =
                    renderer.submit_yuv420_prepared(&scene, &p).unwrap()
                else {
                    panic!("missing YUV")
                };
                ticket
            };
            pending.push((i, submit(&mut fast), submit(&mut full)));
            let saved = fast.gpu_profile_counters()["reused_planar_pixels"] - previous;
            match i {
                0 | 7 | 8 => assert_eq!(saved, 0),
                1 => assert_eq!(saved, 130 * 66),
                2 | 3 | 4 | 6 | 9 | 10 => assert!(saved > 0 && saved < 130 * 66),
                _ => {}
            }
        }
        for (i, a, b) in pending.into_iter().rev() {
            let (a, b) = (a.wait().unwrap(), b.wait().unwrap());
            assert_eq!(a.len(), b.len());
            assert_eq!(a.iter().zip(b).position(|(x, y)| *x != y), None, "step {i}");
        }
    }

    #[test]
    fn same_extent_recycles_only_matching_readback_layouts() {
        let doc = json!({"schema_version":rve_scene::SCHEMA_VERSION, "name":"switch",
            "width":258,"height":130,"fps":{"numerator":30,"denominator":1},
            "duration_frames":2,"seed":0,"background":[1,0,0,1],"fonts":[],"layers":[]});
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let prepared = renderer.prepare_frame(&scene, 0).unwrap();
        let mut tickets = Vec::new();
        let planar_bytes = size(258, 130);
        let rgba_bytes = 1280 * 130;
        // Change the payload while both slots are outstanding, keeping the root alive.
        for (is_planar, expected) in [
            (true, planar_bytes),
            (true, 2 * planar_bytes),
            (false, rgba_bytes),
            (false, 2 * rgba_bytes),
            (true, planar_bytes),
        ] {
            let ticket = if is_planar {
                renderer.submit_yuv420_prepared(&scene, &prepared).unwrap()
            } else {
                crate::VideoOutput::Rgba(renderer.submit_prepared(&scene, &prepared).unwrap())
            };
            tickets.push(ticket);
            assert_eq!(
                renderer.gpu_profile_counters()["readback_pool_bytes"],
                expected
            );
        }
        #[cfg(target_os = "macos")]
        {
            let ticket = renderer.submit_video_prepared(&scene, &prepared).unwrap();
            if let crate::VideoOutput::Native(native) = ticket {
                native.into_pixel().unwrap();
                assert_eq!(renderer.gpu_profile_counters()["readback_pool_bytes"], 0);
            }
        }
        for ticket in tickets.into_iter().rev() {
            match ticket {
                crate::VideoOutput::Rgba(ticket) => {
                    let frame = ticket.wait().unwrap();
                    assert_eq!(frame.rgba.len(), 258 * 130 * 4);
                    assert!(frame.rgba.chunks_exact(4).all(|p| p == [255, 0, 0, 255]));
                }
                crate::VideoOutput::Yuv420(ticket) => {
                    let bytes = ticket.wait().unwrap();
                    assert_eq!(bytes.len(), 258 * 130 * 3 / 2);
                    assert!(bytes[..258 * 130].iter().all(|&v| v == 63));
                }
                #[cfg(target_os = "macos")]
                _ => panic!("unexpected native ticket"),
            }
        }
    }

    #[test]
    fn planar_tickets_preserve_padding_chroma_and_odd_rgba_fallback() {
        let scene = |w, red| {
            let doc = json!({"schema_version": rve_scene::SCHEMA_VERSION, "name":"planar",
                "width":w,"height":18,"fps":{"numerator":30,"denominator":1},
                "duration_frames":2,"seed":0,"background":[red,0,0,1],
                "fonts":[],"layers":[]});
            rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap()
        };
        let mut renderer =
            Renderer::new_with_inputs(&scene(64, 0), RendererInputs::default(), Backend::Gpu)
                .unwrap();
        let mut pending = Vec::new();
        // Cross both workgroup and packed-word boundaries, alternating with RGBA.
        for width in [64, 64, 64, 65, 66, 68, 70, 72, 2] {
            let red = pending.len() % 2;
            let doc = scene(width, red);
            let prepared = renderer.prepare_frame(&doc, 0).unwrap();
            match renderer.submit_yuv420_prepared(&doc, &prepared).unwrap() {
                crate::VideoOutput::Yuv420(ticket) => {
                    assert_eq!(width % 2, 0);
                    pending.push((width, red, ticket));
                }
                crate::VideoOutput::Rgba(ticket) => {
                    assert_eq!(width, 65);
                    assert_eq!(ticket.wait().unwrap().rgba.len(), 65 * 18 * 4);
                }
                #[cfg(target_os = "macos")]
                _ => panic!("unexpected native frame"),
            }
        }
        for (width, red, ticket) in pending.into_iter().rev() {
            let bytes = ticket.wait().unwrap();
            let n = width * 18;
            let codes = if red == 0 {
                [16, 128, 128]
            } else {
                [63, 102, 240]
            };
            assert_eq!(bytes.len(), n * 3 / 2);
            for (data, code) in [&bytes[..n], &bytes[n..n * 5 / 4], &bytes[n * 5 / 4..]]
                .into_iter()
                .zip(codes)
            {
                assert!(
                    data.iter().all(|&v| v == code),
                    "width {width}, expected {code}, got {}",
                    data[0]
                );
            }
        }
        assert_eq!(renderer.gpu_profile_counters()["planar_frames"], 8);
    }
}
