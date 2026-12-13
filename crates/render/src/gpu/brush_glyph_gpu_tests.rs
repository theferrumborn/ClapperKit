use super::*;

#[cfg(test)]
pub(super) mod brush_gpu_tests {
    use super::*;
    use crate::brush::{BrushDab, PreparedBrush, PreparedBrushGrain};
    use crate::{Backend, RendererInputs};
    use serde_json::json;

    fn grain(amount: f32) -> PreparedBrushGrain {
        PreparedBrushGrain {
            device_to_local: [0.8, -0.2, 0.3, 1.1, -9.5, -14.25],
            amount,
            cell_size: 3.25,
            seed: 0x65ab_918e,
        }
    }

    fn plan(
        size: [u32; 2],
        dabs: Vec<BrushDab>,
        hardness: f32,
        grain: PreparedBrushGrain,
    ) -> PreparedBrush {
        let tiles = [size[0].div_ceil(32), size[1].div_ceil(32)];
        let count = tiles[0] * tiles[1];
        let offsets = (0..=count).map(|tile| tile * dabs.len() as u32).collect();
        let indices = (0..count).flat_map(|_| 0..dabs.len() as u32).collect();
        PreparedBrush::from_test_parts(dabs, offsets, indices, tiles, size, grain, hardness)
    }

    fn full_dab(color: [f32; 4]) -> BrushDab {
        BrushDab {
            device_to_nib: [0.001, 0.0, 0.0, 0.001, 0.0, 0.0],
            pigment: color,
        }
    }

    pub(crate) fn parameters(size: [u32; 2]) -> Parameters {
        let mut params = Parameters::new(size[0], size[1]);
        params.color(0, [1.0; 4]);
        params.color(32, [1.0, 0.0, 0.0, 1.0]);
        params
    }

    pub(crate) fn test_float_targets(gpu: &mut GpuRenderer, size: [u32; 2]) {
        gpu.ensure_resources(size[0], size[1]).unwrap();
        let buffer = |label| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: u64::from(size[0]) * u64::from(size[1]) * 16,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        // Only oracle tests add float COPY_SRC; production still reads back one final encoded root.
        let layer = buffer("test-only-readable-brush-layer");
        let mask = buffer("test-only-readable-brush-mask");
        let resources = gpu.resources.as_mut().unwrap();
        resources.layer = layer;
        resources.scratch_a = mask;
    }

    pub(crate) fn read_float_target(gpu: &GpuRenderer, mask: bool) -> Vec<[f32; 4]> {
        gpu.flush_pending_encoder();
        let resources = gpu.resources.as_ref().unwrap();
        let size = u64::from(resources.width) * u64::from(resources.height) * 16;
        let read = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-only-brush-float-oracle-readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("test-only-brush-float-copy"),
            });
        encoder.copy_buffer_to_buffer(
            if mask {
                &resources.scratch_a
            } else {
                &resources.layer
            },
            0,
            &read,
            0,
            size,
        );
        let submission = gpu.queue.submit([encoder.finish()]);
        let (send, receive) = mpsc::sync_channel(1);
        read.slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                send.send(result).unwrap();
            });
        gpu.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(30)),
            })
            .unwrap();
        receive.recv().unwrap().unwrap();
        let mapped = read.slice(..).get_mapped_range().unwrap();
        let pixels = mapped
            .chunks_exact(16)
            .map(|pixel| {
                std::array::from_fn(|channel| {
                    f32::from_le_bytes(pixel[channel * 4..channel * 4 + 4].try_into().unwrap())
                })
            })
            .collect();
        drop(mapped);
        read.unmap();
        pixels
    }

    pub(crate) fn assert_near(actual: [f32; 4], expected: [f64; 4], tolerance: f64) {
        for (channel, (actual_channel, expected_channel)) in actual.iter().zip(expected).enumerate()
        {
            assert!(
                (f64::from(*actual_channel) - expected_channel).abs() <= tolerance,
                "channel {channel}: actual={actual:?}, expected={expected:?}"
            );
        }
    }

    // This oracle evaluates the contract in f64; it never invokes the CPU raster or shader helpers.
    fn oracle(brush: &PreparedBrush, x: u32, y: u32) -> [f64; 4] {
        let noise = |x: i32, y: i32| {
            let mut h = brush.grain.seed
                ^ (x as u32).wrapping_mul(0x9e37_79b9)
                ^ (y as u32).wrapping_mul(0x85eb_ca6b);
            h ^= h >> 16;
            h = h.wrapping_mul(0x7feb_352d);
            h ^= h >> 15;
            h = h.wrapping_mul(0x846c_a68b);
            h ^= h >> 16;
            f64::from(h >> 8) / 16_777_216.0
        };
        let mut result = [0.0; 4];
        let tile = y / 32 * brush.tiles[0] + x / 32;
        for &dab_index in &brush.tile_indices[brush.tile_offsets[tile as usize] as usize
            ..brush.tile_offsets[tile as usize + 1] as usize]
        {
            let dab = &brush.dabs[dab_index as usize];
            let matrix = dab.device_to_nib.map(f64::from);
            let mut coverage = 0.0;
            for [sx, sy] in [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]] {
                let px = f64::from(x) + sx;
                let py = f64::from(y) + sy;
                let nx = matrix[0] * px + matrix[2] * py + matrix[4];
                let ny = matrix[1] * px + matrix[3] * py + matrix[5];
                let radius = nx.hypot(ny);
                let tip = if radius >= 1.0 {
                    0.0
                } else if brush.hardness == 1.0 {
                    1.0
                } else {
                    ((1.0 - radius) / (1.0 - f64::from(brush.hardness))).clamp(0.0, 1.0)
                };
                let factor = if brush.grain.amount == 0.0 {
                    1.0
                } else {
                    let m = brush.grain.device_to_local.map(f64::from);
                    let gx = (m[0] * px + m[2] * py + m[4]) / f64::from(brush.grain.cell_size);
                    let gy = (m[1] * px + m[3] * py + m[5]) / f64::from(brush.grain.cell_size);
                    let ix = gx.floor() as i32;
                    let iy = gy.floor() as i32;
                    let fx = gx - gx.floor();
                    let fy = gy - gy.floor();
                    let top = noise(ix, iy) * (1.0 - fx) + noise(ix + 1, iy) * fx;
                    let bottom = noise(ix, iy + 1) * (1.0 - fx) + noise(ix + 1, iy + 1) * fx;
                    1.0 - f64::from(brush.grain.amount) * (top * (1.0 - fy) + bottom * fy)
                };
                coverage += tip * factor / 4.0;
            }
            let alpha = f64::from(dab.pigment[3]) * coverage;
            for (channel, output) in result.iter_mut().take(3).enumerate() {
                *output = f64::from(dab.pigment[channel]) * alpha + *output * (1.0 - alpha);
            }
            result[3] = alpha + result[3] * (1.0 - alpha);
        }
        result
    }

    #[test]
    fn brush_metadata_metal_order_tile_boundaries_and_whole_opacity() {
        let size = [65, 33];
        let a = full_dab([0.8, 0.1, 0.2, 0.5]);
        let b = full_dab([0.1, 0.2, 0.9, 0.25]);
        let forward = PreparedBrush::from_test_parts(
            vec![a, b],
            vec![0, 2, 3, 3, 4, 5, 6],
            vec![0, 1, 1, 0, 1, 0],
            [3, 2],
            size,
            grain(0.0),
            1.0,
        );
        let mut gpu = GpuRenderer::new().unwrap();
        eprintln!(
            "Scene13 brush direct metadata adapter: {}",
            gpu.adapter_info
        );
        test_float_targets(&mut gpu, size);
        gpu.upload_brush(&forward).unwrap();
        let params = parameters(size);
        gpu.paint_brush(&params, false).unwrap();
        let painted = read_float_target(&gpu, false);
        // Explicit colors make order visible; tile2 is empty even though both nibs geometrically cover it.
        for (point, expected) in [
            ([31, 0], [0.325, 0.0875, 0.3, 0.625]),
            ([32, 0], [0.025, 0.05, 0.225, 0.25]),
            ([64, 0], [0.0; 4]),
            ([31, 32], [0.4, 0.05, 0.1, 0.5]),
            ([32, 32], [0.025, 0.05, 0.225, 0.25]),
            ([64, 32], [0.4, 0.05, 0.1, 0.5]),
        ] {
            assert_near(
                painted[(point[1] * size[0] + point[0]) as usize],
                expected,
                2e-7,
            );
            assert_near(forward.pixel(point[0], point[1]), expected, 2e-7);
        }
        let reversed = plan(
            size,
            vec![
                full_dab([0.1, 0.2, 0.9, 0.25]),
                full_dab([0.8, 0.1, 0.2, 0.5]),
            ],
            1.0,
            grain(0.0),
        );
        gpu.upload_brush(&reversed).unwrap();
        gpu.paint_brush(&params, false).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.4125, 0.075, 0.2125, 0.625],
            2e-7,
        );
        let mut clear = parameters(size);
        clear.color(0, [0.0; 4]);
        gpu.dispatch("clear", &clear).unwrap();
        // Paint excludes whole-layer opacity; the ordinary compositor applies it exactly once.
        let mut composite = parameters(size);
        composite.f32(104, 0.4);
        gpu.dispatch("composite", &composite).unwrap();
        gpu.dispatch("encode", &composite).unwrap();
        assert_eq!(gpu.readback().unwrap().rgba[3], 64);
        assert_eq!(gpu.readback_count, 1);
    }

    #[test]
    fn brush_metadata_metal_soft_reflected_nib_and_negative_continuous_grain_match_oracle() {
        let size = [65, 33];
        let dabs = vec![
            BrushDab {
                device_to_nib: [-0.026, 0.075, 0.04, 0.019, 0.2, -1.2],
                pigment: [0.7, 0.3, 0.6, 0.43],
            },
            BrushDab {
                device_to_nib: [0.04, -0.025, 0.02, 0.055, -1.8, 0.1],
                pigment: [0.15, 0.8, 0.45, 0.71],
            },
        ];
        let brush = plan(size, dabs, 0.32, grain(0.83));
        let mut gpu = GpuRenderer::new().unwrap();
        test_float_targets(&mut gpu, size);
        gpu.upload_brush(&brush).unwrap();
        gpu.paint_brush(&parameters(size), false).unwrap();
        let painted = read_float_target(&gpu, false);
        let mut nonzero = 0;
        let mut max_cpu_error = 0.0_f64;
        let mut max_gpu_error = 0.0_f64;
        for y in 0..size[1] {
            for x in 0..size[0] {
                let expected = oracle(&brush, x, y);
                nonzero += usize::from(expected[3] > 0.0);
                let cpu_pixel = brush.pixel(x, y);
                let gpu_pixel = painted[(y * size[0] + x) as usize];
                for ((cpu_channel, gpu_channel), expected_channel) in
                    cpu_pixel.iter().zip(gpu_pixel).zip(expected)
                {
                    max_cpu_error =
                        max_cpu_error.max((f64::from(*cpu_channel) - expected_channel).abs());
                    max_gpu_error =
                        max_gpu_error.max((f64::from(gpu_channel) - expected_channel).abs());
                }
                assert_near(cpu_pixel, expected, 0.00002);
                assert_near(gpu_pixel, expected, 0.00004);
            }
        }
        eprintln!(
            "Scene13 brush independent f64 oracle pixels={} nonzero={nonzero} maxCPU={max_cpu_error:.12} maxMetal={max_gpu_error:.12}",
            painted.len()
        );
        assert!(nonzero > 200 && nonzero < painted.len());
        assert_eq!(gpu.readback_count, 0);
    }

    #[test]
    fn brush_upload_without_dispatch_and_source_mask_asset_transitions_reuse_slots() {
        let size = [4, 3];
        let source = plan(size, vec![full_dab([0.2, 0.7, 0.9, 0.5])], 1.0, grain(0.0));
        let mask = plan(size, vec![full_dab([1.0, 1.0, 1.0, 0.25])], 1.0, grain(0.0));
        let mut gpu = GpuRenderer::new().unwrap();
        test_float_targets(&mut gpu, size);
        let generation = gpu.resource_generation;
        gpu.upload_brush(&source).unwrap();
        let source_bytes = GpuRenderer::brush_upload_bytes(&source).unwrap();
        let mask_bytes = GpuRenderer::brush_upload_bytes(&mask).unwrap();
        let host_capacity = gpu.brush_host.capacity();
        let expected_footprint = gpu.asset_footprint().slots_and_staging();
        for _ in 0..8 {
            // Both distinct brushes remain resident in the multi-slot LRU cache without thrashing.
            gpu.upload_brush(&source).unwrap();
            gpu.upload_brush(&mask).unwrap();
        }
        assert_eq!(gpu.brush_cache.len(), 2);
        assert_eq!(gpu.brush_cache_bytes, source_bytes + mask_bytes);
        gpu.upload_brush(&source).unwrap();
        let params = parameters(size);
        gpu.paint_brush(&params, false).unwrap();
        gpu.upload_brush(&mask).unwrap();
        gpu.paint_brush(&params, true).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.1, 0.35, 0.45, 0.5],
            2e-7,
        );
        assert_near(read_float_target(&gpu, true)[0], [0.25; 4], 2e-7);
        let mut apply = parameters(size);
        apply.f32(96, 1.0);
        gpu.dispatch("apply_mask", &apply).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.025, 0.0875, 0.1125, 0.125],
            2e-7,
        );
        apply.f32(100, 1.0);
        gpu.upload_brush(&source).unwrap();
        gpu.paint_brush(&params, false).unwrap();
        gpu.dispatch("apply_mask", &apply).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.075, 0.2625, 0.3375, 0.375],
            2e-7,
        );
        let image = LinearImage {
            key: AssetUploadKey::Static(AssetKey {
                data: false,
                emissive: false,
                namespace: None,
                id: "brush-transition".into(),
                width: 1,
                height: 1,
            }),
            width: 1,
            height: 1,
            pixels: vec![[0.1, 0.2, 0.3, 0.4]],
            svg_surface_bytes: 0,
        };
        gpu.upload_asset(&image).unwrap();
        let mut asset_params = parameters(size);
        asset_params.u32(24, 1);
        asset_params.u32(28, 1);
        asset_params.f32(56, 4.0);
        asset_params.f32(60, 3.0);
        asset_params.u32(92, 1);
        gpu.dispatch("paint", &asset_params).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.1, 0.2, 0.3, 0.4],
            2e-7,
        );
        let native = rve_graphics::IndexedRasterImage {
            width: 1,
            height: 1,
            indices: vec![0],
            palette: vec![[255, 0, 0, 128]],
            max_index: 0,
        };
        let palette = PreparedPalette::new(
            &native.palette,
            None,
            rve_scene::FrameRate {
                numerator: 30,
                denominator: 1,
            },
            FrameSample::integer(0),
            FrameSample::integer(0),
        )
        .unwrap();
        gpu.upload_indices("brush-transition-native", &native)
            .unwrap();
        gpu.upload_palette(&palette).unwrap();
        asset_params.u32(PIXEL_BASE + 4, 1);
        gpu.dispatch("paint", &asset_params).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [128.0 / 255.0, 0.0, 0.0, 128.0 / 255.0],
            2e-7,
        );
        gpu.upload_brush(&source).unwrap();
        gpu.paint_brush(&params, false).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.1, 0.35, 0.45, 0.5],
            2e-7,
        );
        assert_eq!(gpu.brush_cache.len(), 2);
        assert_eq!(gpu.brush_cache_bytes, source_bytes + mask_bytes);
        assert_eq!(gpu.brush_host.capacity(), host_capacity);
        assert_eq!(gpu.resource_generation, generation);
        assert_eq!(gpu.readback_count, 0);
        assert!(gpu.asset_footprint().slots_and_staging() >= expected_footprint);
        let dense = plan(
            size,
            (0..12).map(|_| full_dab([0.3, 0.6, 0.9, 0.1])).collect(),
            1.0,
            grain(0.0),
        );
        let dense_bytes = GpuRenderer::brush_upload_bytes(&dense).unwrap();
        gpu.upload_brush(&dense).unwrap();
        let grown = (gpu.brush_cache_bytes, gpu.brush_host.capacity());
        assert!(grown.0 > source_bytes + mask_bytes && grown.1 > host_capacity);
        assert_eq!(gpu.brush_cache.len(), 3);
        assert_eq!(grown.0, source_bytes + mask_bytes + dense_bytes);
        // Switching back to an already cached brush is an instant hit without re-uploading or shrinking.
        gpu.upload_brush(&source).unwrap();
        gpu.paint_brush(&params, false).unwrap();
        assert_eq!((gpu.brush_cache_bytes, gpu.brush_host.capacity()), grown);
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.1, 0.35, 0.45, 0.5],
            2e-7,
        );
        gpu.finish_submissions().unwrap();
        assert_eq!(gpu.pending_small_upload_bytes.get(), 0);
    }

    #[test]
    fn brush_metadata_footprint_charges_device_host_and_largest_pending_copy() {
        let footprint = AssetFootprint {
            linear: 100,
            static_cache: 0,
            indexed: 40,
            brush: 300,
            brush_host: 320,
            glyph_field: 0,
            glyph_field_host: 0,
        };
        assert_eq!(
            footprint.slots_and_staging(),
            100 + 40 + 300 + 320 + 300 + PALETTE_BUFFER_BYTES + MAX_PENDING_SMALL_UPLOAD_BYTES
        );
    }

    #[test]
    fn brush_metadata_upload_owned_budget_exact_boundary_precedes_allocation() {
        let brush = plan(
            [1, 1],
            vec![full_dab([1.0, 1.0, 1.0, 0.5])],
            1.0,
            grain(0.0),
        );
        let mut gpu = GpuRenderer::new().unwrap();
        gpu.ensure_resources(1, 1).unwrap();
        // Independently count header, two CSR offsets, one index and one ten-word dab.
        let metadata_bytes = 80 + 8 + 4 + 40;
        assert_eq!(
            GpuRenderer::brush_upload_bytes(&brush).unwrap(),
            metadata_bytes
        );
        let admitted_slots =
            16 + 4 + metadata_bytes * 3 + PALETTE_BUFFER_BYTES + MAX_PENDING_SMALL_UPLOAD_BYTES;
        let exact_reserve = MAX_OWNED_GPU_BYTES - gpu.live_target_bytes - admitted_slots;
        gpu.backend_reserved_bytes = exact_reserve + 1;
        assert!(matches!(
            gpu.upload_brush(&brush),
            Err(RenderError::ResourceLimit("GPU brush metadata slot budget"))
        ));
        assert!(gpu.brush_cache.is_empty());
        assert_eq!(gpu.brush_cache_bytes, 0);
        assert_eq!(gpu.brush_host.capacity(), 0);
        gpu.backend_reserved_bytes = exact_reserve;
        gpu.upload_brush(&brush).unwrap();
        assert_eq!(gpu.asset_footprint().slots_and_staging(), admitted_slots);
        gpu.finish_submissions().unwrap();
        assert_eq!(gpu.readback_count, 0);
    }

    #[test]
    fn brush_lru_cache_evicts_oldest_when_slots_exceed_cap() {
        let size = [4, 4];
        let mut gpu = GpuRenderer::new().unwrap();
        test_float_targets(&mut gpu, size);
        let brushes: Vec<_> = (0..=MAX_BRUSH_CACHE_SLOTS)
            .map(|i| {
                let c = (i as f32 + 1.0) / (MAX_BRUSH_CACHE_SLOTS as f32 + 2.0);
                plan(
                    size,
                    vec![full_dab([c, 0.5, 1.0 - c, 0.8])],
                    1.0,
                    grain(0.0),
                )
            })
            .collect();
        for brush in &brushes[..MAX_BRUSH_CACHE_SLOTS] {
            gpu.upload_brush(brush).unwrap();
        }
        assert_eq!(gpu.brush_cache.len(), MAX_BRUSH_CACHE_SLOTS);
        // Touch slot 0 so slot 1 becomes the LRU victim.
        gpu.upload_brush(&brushes[0]).unwrap();
        gpu.upload_brush(&brushes[MAX_BRUSH_CACHE_SLOTS]).unwrap();
        assert_eq!(gpu.brush_cache.len(), MAX_BRUSH_CACHE_SLOTS);
        assert!(gpu.brush_cache.iter().any(|e| e.key == brushes[0].digest()));
        assert!(!gpu.brush_cache.iter().any(|e| e.key == brushes[1].digest()));
        assert!(
            gpu.brush_cache
                .iter()
                .any(|e| e.key == brushes[MAX_BRUSH_CACHE_SLOTS].digest())
        );
    }

    #[test]
    fn brush_full_layer_cpu_metal_tint_gradient_mask_effect_and_opacity() {
        let content = json!({"type":"brush_stroke","stroke":{"source":{"type":"inline","path":{"commands":[{"type":"move","to":[4,8]},{"type":"line","to":[60,8]}]}},"width":15,"spacing":3,"tip":{"aspect":1.8,"angle_deg":25,"hardness":0.4},"opacity":0.38,"pigment_variation":0.6,"jitter":0.12,"grain":{"amount":0.7,"cell_size":2.5},"seed":932}});
        let mut mask = content.clone();
        mask["stroke"]["width"] = json!(10);
        mask["stroke"]["seed"] = json!(18);
        let scene:Scene=serde_json::from_value(json!({"schema_version":13,"name":"paired procedural brush layer","width":65,"height":33,"fps":{"numerator":30,"denominator":1},"duration_frames":3,"fonts":[],"background":[0,0,0,0],"layers":[{"id":"brush","content":content,"color":[0.8,0.3,0.6,0.7],"gradient":{"type":"linear","start":[0,0],"end":[64,0],"stops":[{"offset":0,"color":[0.3,0.9,0.6,0.7]},{"offset":1,"color":[1,0.4,0.8,0.9]}]},"transform":{"x":0.25,"y":8.5,"opacity":0.6},"effects":[{"type":"blur","sigma":0.7}],"mask":{"content":mask,"transform":{"y":8},"invert":true}}]})).unwrap();
        let mut cpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let mut first = None;
        for frame in [0, 2, 0] {
            let reference = cpu.render(&scene, frame).unwrap();
            let actual = gpu.render(&scene, frame).unwrap();
            let max = reference
                .rgba
                .iter()
                .zip(&actual.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            eprintln!(
                "Scene13 full brush layer frame={frame} CPU/Metal maximum RGBA8 difference={max}"
            );
            assert!(max <= 2, "full brush layer max encoded difference {max}");
            assert!(actual.rgba.chunks_exact(4).any(|p| p[3] > 0));
            if let Some(first) = &first {
                assert_eq!(&actual.rgba, first);
            } else {
                first = Some(actual.rgba);
            }
        }
        assert_eq!(gpu.gpu.as_ref().unwrap().readback_count, 3);
    }
}

#[cfg(test)]
mod glyph_field_gpu_tests {
    use super::brush_gpu_tests::{assert_near, parameters, read_float_target, test_float_targets};
    use super::*;
    use crate::glyph_field::{GlyphBlob, PreparedGlyphField};
    use crate::{Backend, RendererInputs};
    use serde_json::json;

    fn shaped_grid(
        target: [u32; 2],
        operation: u32,
        smoothness: f32,
        edge: f32,
        blobs: Vec<GlyphBlob>,
    ) -> PreparedGlyphField {
        // These independent scalar samples bypass glyph masks, thresholding and both EDT passes.
        let values = vec![
            4., 4., 4., 4., 4., 4., 1., -0.5, 1., 4., 4., -0.5, -2., -0.5, 4., 4., 1., -0.5, 1.,
            4., 4., 4., 4., 4., 4.,
        ];
        let matrix = [-0.08, 0.015, 0.02, 0.12, 5.0, -0.5];
        PreparedGlyphField::from_test_parts(
            values,
            [5, 5],
            4.,
            1.,
            false,
            matrix,
            matrix,
            blobs,
            operation,
            smoothness,
            edge,
            target,
        )
    }

    fn empty_grid(target: [u32; 2], edge: f32, blobs: Vec<GlyphBlob>) -> PreparedGlyphField {
        PreparedGlyphField::from_test_parts(
            vec![8.],
            [1, 1],
            8.,
            1.,
            true,
            [1., 0., 0., 1., 0., 0.],
            [1., 0., 0., 1., 0., 0.],
            blobs,
            0,
            0.7,
            edge,
            target,
        )
    }

    // This f64 oracle uses independent weighted bilinear interpolation and analytic circle distances.
    // It never calls production CPU distance, coverage, interpolation, smoothing or EDT routines.
    fn oracle(field: &PreparedGlyphField, x: u32, y: u32) -> f64 {
        let mapped = |m: [f32; 6], x: f64, y: f64| {
            [
                f64::from(m[0]) * x + f64::from(m[2]) * y + f64::from(m[4]),
                f64::from(m[1]) * x + f64::from(m[3]) * y + f64::from(m[5]),
            ]
        };
        let minimum = |a: f64, b: f64| {
            let k = f64::from(field.smoothness);
            if k == 0.0 {
                a.min(b)
            } else {
                let h = (1.0 - (a - b).abs() / k).max(0.0);
                a.min(b) - k * h * h / 4.0
            }
        };
        let mut coverage = 0.0;
        for [dx, dy] in [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]] {
            let px = f64::from(x) + dx;
            let py = f64::from(y) + dy;
            let [gx, gy] = mapped(field.device_to_grid, px, py);
            let [width, height] = field.grid.size;
            let glyph = if field.grid.empty
                || gx < 0.0
                || gy < 0.0
                || gx > f64::from(width - 1)
                || gy > f64::from(height - 1)
            {
                f64::from(field.grid.range)
            } else {
                let ix = gx.floor() as u32;
                let iy = gy.floor() as u32;
                let nx = (ix + 1).min(width - 1);
                let ny = (iy + 1).min(height - 1);
                let fx = gx - f64::from(ix);
                let fy = gy - f64::from(iy);
                let value = |a, b| f64::from(field.grid.values[(b * width + a) as usize]);
                value(ix, iy) * (1.0 - fx) * (1.0 - fy)
                    + value(nx, iy) * fx * (1.0 - fy)
                    + value(ix, ny) * (1.0 - fx) * fy
                    + value(nx, ny) * fx * fy
            };
            let mut distance = glyph;
            if let Some(first) = field.blobs.first() {
                let [lx, ly] = mapped(field.device_to_local, px, py);
                let circle = |blob: &GlyphBlob| {
                    (lx - f64::from(blob.center[0])).hypot(ly - f64::from(blob.center[1]))
                        - f64::from(blob.radius)
                };
                let mut circles = circle(first);
                for blob in &field.blobs[1..] {
                    circles = minimum(circles, circle(blob));
                }
                distance = if field.operation == 0 {
                    minimum(glyph, circles)
                } else {
                    -minimum(-glyph, -circles)
                };
            }
            coverage += if field.soft_edge == 0.0 {
                f64::from(u8::from(distance <= 0.0))
            } else {
                (0.5 - distance / f64::from(field.soft_edge)).clamp(0.0, 1.0)
            };
        }
        coverage * 0.25
    }

    #[test]
    fn glyph_field_metal_scalar_grid_union_intersection_and_reflected_sampling_match_oracle() {
        let size = [65, 33];
        let blobs = || {
            vec![
                GlyphBlob {
                    center: [1.4, 2.2],
                    radius: 1.0,
                },
                GlyphBlob {
                    center: [3.0, 1.4],
                    radius: 0.7,
                },
                GlyphBlob {
                    center: [-0.6, 2.0],
                    radius: 1.1,
                },
            ]
        };
        let mut gpu = GpuRenderer::new().unwrap();
        eprintln!("Scene14 direct glyph field adapter: {}", gpu.adapter_info);
        test_float_targets(&mut gpu, size);
        let mut maximum_cpu = 0.0_f64;
        let mut maximum_gpu = 0.0_f64;
        let mut union_sum = 0.0;
        let mut intersection_sum = 0.0;
        for (operation, smoothness, circles) in [
            (0, 0.6, blobs()),
            (1, 0.6, blobs()),
            (0, 0.0, blobs()),
            (1, 0.0, blobs()),
            (0, 0.6, Vec::new()),
            (1, 0.6, Vec::new()),
        ] {
            let field = shaped_grid(size, operation, smoothness, 0.8, circles);
            gpu.upload_glyph_field(&field).unwrap();
            gpu.paint_glyph_field(&parameters(size), false).unwrap();
            let pixels = read_float_target(&gpu, false);
            let mut sum = 0.0;
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let expected = oracle(&field, x, y);
                    let cpu = field.pixel(x, y);
                    let actual = pixels[(y * size[0] + x) as usize];
                    maximum_cpu = maximum_cpu.max((f64::from(cpu[3]) - expected).abs());
                    maximum_gpu = maximum_gpu.max((f64::from(actual[3]) - expected).abs());
                    assert_near(cpu, [expected; 4], 0.00002);
                    assert_near(actual, [expected; 4], 0.00004);
                    sum += expected;
                }
            }
            assert!(sum > 20.0 && sum < pixels.len() as f64);
            if smoothness == 0.6 && !field.blobs.is_empty() {
                if operation == 0 {
                    union_sum = sum;
                } else {
                    intersection_sum = sum;
                }
            }
        }
        assert!(
            union_sum > intersection_sum * 1.5,
            "operations must alter actual coverage"
        );
        assert_eq!(gpu.readback_count, 0);
        eprintln!(
            "Scene14 independent scalar-grid oracle maxCPU={maximum_cpu:.12} maxMetal={maximum_gpu:.12}"
        );
    }

    #[test]
    fn glyph_field_metal_hard_four_samples_empty_identity_and_completed_source_tint() {
        let size = [3, 3];
        let mut gpu = GpuRenderer::new().unwrap();
        test_float_targets(&mut gpu, size);
        for operation in [0, 1] {
            let field = PreparedGlyphField::from_test_parts(
                vec![4., 4., 4., 4., -4., 4., 4., 4., 4.],
                size,
                4.,
                1.,
                false,
                [1., 0., 0., 1., 0., 0.],
                [1., 0., 0., 1., 0., 0.],
                Vec::new(),
                operation,
                0.,
                0.,
                size,
            );
            // Exercise the header opcode even if preparation canonicalizes an irrelevant zero-blob op.
            gpu.glyph_field_key = None;
            gpu.upload_glyph_field(&field).unwrap();
            let mut params = parameters(size);
            params.color(0, [0.15, 0.3, 0.45, 0.5]);
            gpu.paint_glyph_field(&params, false).unwrap();
            let pixels = read_float_target(&gpu, false);
            for y in 0..3 {
                for x in 0..3 {
                    let coverage = if x < 2 && y < 2 { 0.25 } else { 0.0 };
                    assert_near(field.pixel(x, y), [coverage; 4], 0.0);
                    assert_near(
                        pixels[(y * 3 + x) as usize],
                        [
                            0.15 * coverage,
                            0.3 * coverage,
                            0.45 * coverage,
                            0.5 * coverage,
                        ],
                        1e-7,
                    );
                }
            }
        }
        let empty = empty_grid(size, 0.0, Vec::new());
        gpu.upload_glyph_field(&empty).unwrap();
        gpu.paint_glyph_field(&parameters(size), false).unwrap();
        assert!(
            read_float_target(&gpu, false)
                .iter()
                .all(|pixel| *pixel == [0.; 4])
        );
        assert_eq!(gpu.readback_count, 0);
    }

    #[test]
    fn glyph_field_upload_without_draw_mask_asset_and_grown_slot_reuse() {
        let size = [8, 8];
        let source = empty_grid(
            size,
            1.0,
            vec![GlyphBlob {
                center: [3.5, 3.5],
                radius: 2.1,
            }],
        );
        let mask = empty_grid(
            size,
            2.0,
            vec![GlyphBlob {
                center: [4.5, 3.5],
                radius: 1.8,
            }],
        );
        let mut gpu = GpuRenderer::new().unwrap();
        test_float_targets(&mut gpu, size);
        let generation = gpu.resource_generation;
        gpu.upload_glyph_field(&source).unwrap();
        let original_capacity = (gpu.glyph_field_capacity, gpu.glyph_field_host.capacity());
        for _ in 0..8 {
            // No dispatch follows these writes; changed-upload barriers must submit and drain them.
            gpu.upload_glyph_field(&source).unwrap();
            gpu.upload_glyph_field(&mask).unwrap();
        }
        let params = parameters(size);
        gpu.upload_glyph_field(&source).unwrap();
        gpu.paint_glyph_field(&params, false).unwrap();
        gpu.upload_glyph_field(&mask).unwrap();
        gpu.paint_glyph_field(&params, true).unwrap();
        let mut apply = parameters(size);
        apply.f32(96, 1.0);
        gpu.dispatch("apply_mask", &apply).unwrap();
        let pixels = read_float_target(&gpu, false);
        for y in 0..size[1] {
            for x in 0..size[0] {
                let expected = oracle(&source, x, y) * oracle(&mask, x, y);
                assert_near(pixels[(y * size[0] + x) as usize], [expected; 4], 0.00004);
            }
        }
        let image = LinearImage {
            key: AssetUploadKey::Static(AssetKey {
                data: false,
                emissive: false,
                namespace: None,
                id: "glyph-field-transition".into(),
                width: 1,
                height: 1,
            }),
            width: 1,
            height: 1,
            pixels: vec![[0.1, 0.2, 0.3, 0.4]],
            svg_surface_bytes: 0,
        };
        gpu.upload_asset(&image).unwrap();
        let mut asset_params = parameters(size);
        asset_params.u32(24, 1);
        asset_params.u32(28, 1);
        asset_params.f32(56, 8.0);
        asset_params.f32(60, 8.0);
        asset_params.u32(92, 1);
        gpu.dispatch("paint", &asset_params).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.1, 0.2, 0.3, 0.4],
            2e-7,
        );
        let native = rve_graphics::IndexedRasterImage {
            width: 1,
            height: 1,
            indices: vec![0],
            palette: vec![[255, 0, 0, 128]],
            max_index: 0,
        };
        let palette = PreparedPalette::new(
            &native.palette,
            None,
            rve_scene::FrameRate {
                numerator: 30,
                denominator: 1,
            },
            FrameSample::integer(0),
            FrameSample::integer(0),
        )
        .unwrap();
        gpu.upload_indices("glyph-field-index-transition", &native)
            .unwrap();
        gpu.upload_palette(&palette).unwrap();
        asset_params.u32(PIXEL_BASE + 4, 1);
        gpu.dispatch("paint", &asset_params).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [128.0 / 255.0, 0.0, 0.0, 128.0 / 255.0],
            2e-7,
        );
        let brush = crate::brush::PreparedBrush::from_test_parts(
            vec![crate::brush::BrushDab {
                device_to_nib: [0.01, 0.0, 0.0, 0.01, 0.0, 0.0],
                pigment: [0.6, 0.2, 0.1, 0.5],
            }],
            vec![0, 1],
            vec![0],
            [1, 1],
            size,
            crate::brush::PreparedBrushGrain {
                device_to_local: [1., 0., 0., 1., 0., 0.],
                amount: 0.,
                cell_size: 1.,
                seed: 0,
            },
            1.,
        );
        gpu.upload_brush(&brush).unwrap();
        gpu.paint_brush(&params, false).unwrap();
        assert_near(
            read_float_target(&gpu, false)[0],
            [0.3, 0.1, 0.05, 0.5],
            2e-7,
        );
        let grown = PreparedGlyphField::from_test_parts(
            vec![8.; 64 * 64],
            [64, 64],
            8.,
            1.,
            true,
            [1., 0., 0., 1., 0., 0.],
            [1., 0., 0., 1., 0., 0.],
            vec![GlyphBlob {
                center: [3.5, 3.5],
                radius: 2.1,
            }],
            0,
            0.7,
            1.,
            size,
        );
        gpu.upload_glyph_field(&grown).unwrap();
        let grown_capacity = (gpu.glyph_field_capacity, gpu.glyph_field_host.capacity());
        assert!(grown_capacity.0 > original_capacity.0 && grown_capacity.1 > original_capacity.1);
        gpu.upload_glyph_field(&source).unwrap();
        gpu.paint_glyph_field(&params, false).unwrap();
        assert_eq!(
            (gpu.glyph_field_capacity, gpu.glyph_field_host.capacity()),
            grown_capacity
        );
        let pixels = read_float_target(&gpu, false);
        for y in 0..size[1] {
            for x in 0..size[0] {
                assert_near(
                    pixels[(y * size[0] + x) as usize],
                    [oracle(&source, x, y); 4],
                    0.00004,
                );
            }
        }
        assert_eq!(gpu.resource_generation, generation);
        assert_eq!(gpu.readback_count, 0);
        gpu.finish_submissions().unwrap();
        assert_eq!(gpu.pending_small_upload_bytes.get(), 0);
    }

    #[test]
    fn glyph_field_owned_footprint_and_exact_one_gib_admission_precede_allocation() {
        let footprint = AssetFootprint {
            linear: 100,
            static_cache: 0,
            indexed: 40,
            brush: 300,
            brush_host: 320,
            glyph_field: 600,
            glyph_field_host: 640,
        };
        assert_eq!(
            footprint.slots_and_staging(),
            100 + 40
                + 300
                + 320
                + 600
                + 640
                + 600
                + PALETTE_BUFFER_BYTES
                + MAX_PENDING_SMALL_UPLOAD_BYTES
        );
        let field = empty_grid([1, 1], 0., Vec::new());
        let mut gpu = GpuRenderer::new().unwrap();
        gpu.ensure_resources(1, 1).unwrap();
        let metadata = 128 + 4;
        assert_eq!(
            GpuRenderer::glyph_field_upload_bytes(&field).unwrap(),
            metadata
        );
        let slots = 16 + 4 + 3 * metadata + PALETTE_BUFFER_BYTES + MAX_PENDING_SMALL_UPLOAD_BYTES;
        let reserve = MAX_OWNED_GPU_BYTES - gpu.live_target_bytes - slots;
        gpu.backend_reserved_bytes = reserve + 1;
        assert!(matches!(
            gpu.upload_glyph_field(&field),
            Err(RenderError::ResourceLimit(
                "GPU glyph field metadata slot budget"
            ))
        ));
        assert!(gpu.glyph_field.is_none());
        assert_eq!(
            (gpu.glyph_field_capacity, gpu.glyph_field_host.capacity()),
            (0, 0)
        );
        gpu.backend_reserved_bytes = reserve;
        gpu.upload_glyph_field(&field).unwrap();
        assert_eq!(gpu.asset_footprint().slots_and_staging(), slots);
        // Force a fresh private admission check of the same reused slot one byte below the ceiling.
        gpu.glyph_field_key = None;
        gpu.backend_reserved_bytes = reserve - 1;
        gpu.upload_glyph_field(&field).unwrap();
        gpu.finish_submissions().unwrap();
        assert_eq!(gpu.readback_count, 0);
    }

    #[test]
    fn glyph_field_full_layer_cpu_metal_font_mask_gradient_effects_and_opacity() {
        let content = json!({"type":"glyph_field","field":{
            "glyph":{"text":"O","font":"body","size":28,"max_width":80,
                "alpha_threshold":128,"texel_size":1,"distance_range":10},
            "blobs":[{"center":[22,24],"radius":10,"animations":[{"property":"x",
                "keyframes":[{"frame":0,"value":21},{"frame":2,"value":30}]}]}],
            "operation":"union","smoothness":2,"soft_edge":1}});
        let mut mask = content.clone();
        mask["field"]["glyph"]["text"] = json!("B");
        mask["field"]["operation"] = json!("intersection");
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":14,"name":"paired glyph field source and mask",
            "width":96,"height":72,"fps":{"numerator":30,"denominator":1},
            "duration_frames":3,"background":[0,0,0,0],
            "fonts":[{"id":"body","path":"fonts/body.ttf","family":"Noto Sans"}],
            "layers":[{"id":"glyph","content":content,"color":[0.8,0.3,0.6,0.7],
                "gradient":{"type":"linear","start":[0,0],"end":[90,0],
                    "stops":[{"offset":0,"color":[0.3,0.9,0.6,0.7]},
                        {"offset":1,"color":[1,0.4,0.8,0.9]}]},
                "transform":{"x":3.25,"y":0.5,"opacity":0.6},
                "effects":[{"type":"blur","sigma":0.7}],
                "mask":{"content":mask,"transform":{"x":8,"y":4},"invert":true}}]
        }))
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        let mut cpu = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
        let mut gpu = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
        let mut first = None;
        for frame in [0, 2, 0] {
            let expected = cpu.render(&scene, frame).unwrap();
            let actual = gpu.render(&scene, frame).unwrap();
            let maximum = expected
                .rgba
                .iter()
                .zip(&actual.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            eprintln!(
                "Scene14 full glyph field frame={frame} CPU/Metal maximum RGBA8 difference={maximum}"
            );
            assert!(maximum <= 8, "unchanged direct renderer bound: {maximum}");
            assert!(actual.rgba.chunks_exact(4).any(|p| p[3] > 0));
            if frame == 0 {
                if let Some(first) = &first {
                    // Compare the repeated seek, while the independently animated frame may differ.
                    assert!(&actual.rgba == first, "repeated frame zero RGBA changed");
                } else {
                    first = Some(actual.rgba);
                }
            } else if let Some(first) = &first {
                assert!(
                    &actual.rgba != first,
                    "animated frame two must change visible geometry"
                );
            }
        }
        assert_eq!(gpu.gpu.as_ref().unwrap().readback_count, 3);
    }
}
