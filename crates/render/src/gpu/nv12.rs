// Preserve the resolved sRGB bytes and share the encoder's transfer table.
// CoreVideo owns the destination. No host mapping or CPU plane copy is required.
use super::*;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFType};
use objc2_core_video::*;
use objc2_metal::{MTLPixelFormat, MTLTexture, MTLTextureType, MTLTextureUsage};
use std::ptr::NonNull;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use wgpu::{hal::api::Metal, util::DeviceExt};

pub struct NativeFrame {
    surface: Surface,
    pending: Option<(wgpu::Device, Fence)>,
}

#[derive(Clone)]
struct Surface {
    pixel: CFRetained<CVPixelBuffer>,
    _planes: [CFRetained<CVMetalTexture>; 2],
}

// SAFETY: only retained CoreVideo references cross threads. The callback
// releases its copies without accessing data. Pixel access waits for Metal.
unsafe impl Send for Surface {}

#[derive(Clone)]
struct Fence {
    index: wgpu::SubmissionIndex,
    done: Arc<AtomicBool>,
}

impl Fence {
    fn wait(&self, device: &wgpu::Device) -> Result<(), RenderError> {
        if !self.done.load(Ordering::Acquire) {
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(self.index.clone()),
                    timeout: Some(Duration::from_secs(30)),
                })
                .map_err(gpu_error)?;
        }
        Ok(())
    }
}

impl NativeFrame {
    pub fn into_pixel(self) -> Result<CFRetained<CVPixelBuffer>, RenderError> {
        if let Some((device, fence)) = self.pending {
            fence.wait(&device)?;
        }
        Ok(self.surface.pixel)
    }
}

pub(super) fn plane_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    let feature = wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    if adapter.features().contains(feature)
        && [wgpu::TextureFormat::R8Unorm, wgpu::TextureFormat::Rg8Unorm]
            .into_iter()
            .all(|format| {
                let caps = adapter.get_texture_format_features(format);
                caps.allowed_usages
                    .contains(wgpu::TextureUsages::STORAGE_BINDING)
                    && caps
                        .flags
                        .contains(wgpu::TextureFormatFeatureFlags::STORAGE_WRITE_ONLY)
            })
    {
        feature
    } else {
        wgpu::Features::empty()
    }
}

pub(super) struct Converter {
    pending: std::collections::VecDeque<Fence>,
    cache: CFRetained<CVMetalTextureCache>,
    pipeline: wgpu::ComputePipeline,
    direct: Option<wgpu::ComputePipeline>,
    table: wgpu::Buffer,
}

impl Converter {
    fn new(device: &wgpu::Device) -> Option<Self> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: the HAL guard keeps the same Metal device alive during creation.
        let cache = unsafe {
            let hal = device.as_hal::<Metal>()?;
            if CVMetalTextureCache::create(
                None,
                None,
                hal.raw_device(),
                None,
                NonNull::from(&mut raw),
            ) != 0
            {
                return None;
            }
            CFRetained::from_raw(NonNull::new(raw)?)
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bt709-nv12"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("bt709.wgsl"), include_str!("nv12.wgsl")).into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("bt709-nv12"),
            layout: None,
            module: &shader,
            entry_point: Some("convert"),
            compilation_options: Default::default(),
            cache: None,
        });
        let direct = device
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
            .then(|| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("bt709-nv12-planes"),
                    layout: None,
                    module: &shader,
                    entry_point: Some("convert_planes"),
                    compilation_options: Default::default(),
                    cache: None,
                })
            });
        let table = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("bt709-transfer"),
            usage: wgpu::BufferUsages::STORAGE,
            contents: bytemuck::cast_slice(&crate::bt709_transfer_table()),
        });
        Some(Self {
            pending: Default::default(),
            cache,
            pipeline,
            direct,
            table,
        })
    }

    fn surface(
        &self,
        device: &wgpu::Device,
        w: u32,
        h: u32,
        direct: bool,
    ) -> Option<(NativeFrame, [wgpu::Texture; 2])> {
        // SAFETY: CoreVideo returns retained objects. The IOSurface, its CV
        // wrappers and the imported plane textures live through command completion.
        unsafe {
            let empty = CFDictionary::<CFType, CFType>::empty();
            let values: [&CFType; 2] = [empty.as_ref(), CFBoolean::new(true).as_ref()];
            let attrs = CFDictionary::from_slices(
                &[
                    kCVPixelBufferIOSurfacePropertiesKey,
                    kCVPixelBufferMetalCompatibilityKey,
                ],
                &values,
            );
            let mut raw = std::ptr::null_mut();
            if CVPixelBufferCreate(
                None,
                w as usize,
                h as usize,
                kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                Some((*attrs).as_ref()),
                NonNull::from(&mut raw),
            ) != 0
            {
                return None;
            }
            let pixel = CFRetained::from_raw(NonNull::new(raw)?);
            // Ask CoreVideo for shader-writable planes only on the direct path.
            let usage =
                objc2_core_foundation::CFNumber::new_i64(MTLTextureUsage::ShaderWrite.0 as i64);
            let texture_attrs = CFDictionary::from_slices(&[kCVMetalTextureUsage], &[&*usage]);
            let plane = |index: usize, fmt, format| {
                let width = w >> index;
                let height = h >> index;
                let mut raw = std::ptr::null_mut();
                if CVMetalTextureCache::create_texture_from_image(
                    None,
                    &self.cache,
                    &pixel,
                    direct.then_some((*texture_attrs).as_ref()),
                    fmt,
                    width as usize,
                    height as usize,
                    index,
                    NonNull::from(&mut raw),
                ) != 0
                {
                    return None;
                }
                let cv = CFRetained::from_raw(NonNull::new(raw)?);
                let texture = CVMetalTextureGetTexture(&cv)?;
                if direct && !texture.usage().contains(MTLTextureUsage::ShaderWrite) {
                    return None;
                }
                let size = wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                };
                // Each plane is a single full-size mip of its own Metal format.
                let hal = wgpu::hal::metal::Device::texture_from_raw(
                    texture,
                    format,
                    MTLTextureType::Type2D,
                    1,
                    1,
                    size.into(),
                    None,
                );
                let imported = device.create_texture_from_hal::<Metal>(
                    hal,
                    &wgpu::TextureDescriptor {
                        label: Some("nv12-plane"),
                        size,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: if direct {
                            wgpu::TextureUsages::STORAGE_BINDING
                        } else {
                            wgpu::TextureUsages::COPY_DST
                        },
                        view_formats: &[],
                    },
                    wgpu::TextureUses::UNINITIALIZED,
                );
                Some((cv, imported))
            };
            let (y, ty) = plane(0, MTLPixelFormat::R8Unorm, wgpu::TextureFormat::R8Unorm)?;
            let (uv, tuv) = plane(1, MTLPixelFormat::RG8Unorm, wgpu::TextureFormat::Rg8Unorm)?;
            Some((
                NativeFrame {
                    surface: Surface {
                        pixel,
                        _planes: [y, uv],
                    },
                    pending: None,
                },
                [ty, tuv],
            ))
        }
    }
}

impl GpuRenderer {
    // Retire the oldest submission before allocating a third surface. A ticket
    // may be dropped or consumed out of order, independently of this queue.
    pub(super) fn retire_video(&mut self, keep: usize) -> Result<(), RenderError> {
        if let Some(video) = &mut self.video {
            while let Some(fence) = video.pending.front() {
                if video.pending.len() <= keep && !fence.done.load(Ordering::Acquire) {
                    break;
                }
                fence.wait(&self.device)?;
                video.pending.pop_front();
            }
        }
        Ok(())
    }

    pub(super) fn submit_video_surface(
        &mut self,
        mut output: NativeFrame,
        encoder: wgpu::CommandEncoder,
        deferred: bool,
    ) -> Result<NativeFrame, RenderError> {
        let index = self.queue.submit([encoder.finish()]);
        let done = Arc::new(AtomicBool::new(false));
        let fence = Fence {
            index,
            done: done.clone(),
        };
        let retained = output.surface.clone();
        // Keep both imported planes alive even on cancellation or wait timeout.
        self.queue.on_submitted_work_done(move || {
            drop(retained);
            done.store(true, Ordering::Release);
        });
        if deferred {
            self.video
                .as_mut()
                .unwrap()
                .pending
                .push_back(fence.clone());
            output.pending = Some((self.device.clone(), fence));
            self.profile.deferred_nv12_frames += 1;
        } else {
            fence.wait(&self.device)?;
        }
        Ok(output)
    }

    pub(super) fn encode_nv12(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<Option<NativeFrame>, RenderError> {
        let target = self.resources.as_ref().unwrap();
        let (w, h) = (target.width, target.height);
        let pitch = w.next_multiple_of(256);
        let bytes = u64::from(pitch) * u64::from(h) * 3 / 2;
        let reserve = bytes * 4 + 524288;
        if (w | h) & 1 != 0
            || target.layer.size() < bytes
            || self.peak_owned_bytes.saturating_add(reserve) > MAX_OWNED_GPU_BYTES
        {
            return Ok(None);
        }
        if self.video.is_none() {
            self.video = Converter::new(&self.device);
        }
        let Some(converter) = &self.video else {
            return Ok(None);
        };
        if let Some(pipeline) = &converter.direct
            && let Some((output, planes)) = converter.surface(&self.device, w, h, true)
        {
            // Each work item fully overwrites one chroma cell and all four luma pixels.
            let views = planes
                .each_ref()
                .map(|plane| plane.create_view(&Default::default()));
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("nv12-planes"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&target.output_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: converter.table.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&views[0]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&views[1]),
                    },
                ],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("nv12-planes"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
            self.peak_owned_bytes += reserve;
            self.profile.direct_nv12_frames += 1;
            return Ok(Some(output));
        }
        let Some((output, planes)) = converter.surface(&self.device, w, h, false) else {
            return Ok(None);
        };
        self.peak_owned_bytes += reserve;
        // The last layer is dead after resolve. Leave both retained scratch planes intact.
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nv12-pack"),
            layout: &converter.pipeline.get_bind_group_layout(0),
            entries: &[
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
            ],
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("nv12-pack"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&converter.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(32), h.div_ceil(16), 1);
        }
        for (index, texture) in planes.iter().enumerate() {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &target.layer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: index as u64 * u64::from(pitch) * u64::from(h),
                        bytes_per_row: Some(pitch),
                        rows_per_image: None,
                    },
                },
                texture.as_image_copy(),
                texture.size(),
            );
        }
        Ok(Some(output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, RendererInputs};
    use serde_json::json;

    #[test]
    fn native_continuation_requires_matching_last_surface() {
        let scene = |level: f32| {
            let doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"repeat",
                "width":258,"height":130,"fps":{"numerator":30,"denominator":1},
                "duration_frames":2,"seed":0,"background":[level,0.,0.,1.],
                "fonts":[],"layers":[]});
            rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap()
        };
        let a = scene(0.);
        let b = scene(1.);
        let mut r = Renderer::new_with_inputs(&a, RendererInputs::default(), Backend::Gpu).unwrap();
        // First frame, held exposure, changed background, seek and independent tickets.
        for (s, index, independent, repeated) in [
            (&a, 0, false, false),
            (&a, 1, false, true),
            (&a, 0, false, true),
            (&b, 0, false, false),
            (&a, 0, false, false),
            (&a, 0, true, false),
            (&a, 1, false, true),
        ] {
            let p = r.prepare_frame(s, index).unwrap();
            let out = if independent {
                Some(r.submit_video_prepared(s, &p).unwrap())
            } else {
                r.submit_video_continuation(s, &p).unwrap()
            };
            assert_eq!(out.is_none(), repeated);
            if let Some(out) = out {
                let crate::VideoOutput::Native(ticket) = out else {
                    panic!("expected native")
                };
                ticket.into_pixel().unwrap();
            }
        }
        // An intervening host read breaks the native delivery chain.
        let p = r.prepare_frame(&a, 0).unwrap();
        r.submit_prepared(&a, &p).unwrap().wait().unwrap();
        assert!(matches!(
            r.submit_video_continuation(&a, &p).unwrap(),
            Some(crate::VideoOutput::Native(_))
        ));
    }

    #[test]
    fn native_tickets_can_be_abandoned_and_read_in_reverse_after_renderer_drop() {
        let scene_for = |level: f32| {
            let doc = json!({"schema_version": rve_scene::SCHEMA_VERSION, "name":"handoff",
                "width":258,"height":130,"fps":{"numerator":30,"denominator":1},
                "duration_frames":2,"seed":0,"background":[level,level,level,1.0],
                "fonts":[],"layers":[]});
            rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap()
        };
        let mut renderer =
            Renderer::new_with_inputs(&scene_for(0.), RendererInputs::default(), Backend::Gpu)
                .unwrap();
        let mut kept = Vec::new();
        for i in 0..12 {
            let scene = scene_for((i % 2) as f32);
            let prepared = renderer.prepare_frame(&scene, 0).unwrap();
            let crate::VideoOutput::Native(ticket) =
                renderer.submit_video_prepared(&scene, &prepared).unwrap()
            else {
                panic!("missing NV12 surface");
            };
            assert!(ticket.pending.is_some());
            assert!(
                renderer
                    .gpu
                    .as_ref()
                    .unwrap()
                    .video
                    .as_ref()
                    .unwrap()
                    .pending
                    .len()
                    <= 2
            );
            if i % 3 != 0 {
                kept.push((ticket, if i % 2 == 0 { 16 } else { 235 }));
            }
        }
        assert_eq!(renderer.gpu_profile_counters()["deferred_nv12_frames"], 12);
        drop(renderer);
        std::thread::spawn(move || {
            for (ticket, expected) in kept.into_iter().rev() {
                let pixel = ticket.into_pixel().unwrap();
                // SAFETY: wait succeeded and the first luma byte is read under lock.
                unsafe {
                    let flags = CVPixelBufferLockFlags::empty();
                    assert_eq!(CVPixelBufferLockBaseAddress(&pixel, flags), 0);
                    let ptr = CVPixelBufferGetBaseAddressOfPlane(&pixel, 0).cast::<u8>();
                    assert!(!ptr.is_null());
                    let actual = *ptr;
                    assert_eq!(CVPixelBufferUnlockBaseAddress(&pixel, flags), 0);
                    assert_eq!(actual, expected);
                }
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn native_nv12_matches_straight_rgba_with_alpha_and_partial_groups() {
        let layers: Vec<_> = (0..36)
            .map(|n| {
                json!({
                    "id":format!("p{n}"),
                    "content":{"type":"circle","radius":18.5},
                    "transform":{"x":(n*37)%258,"y":(n*13)%130},
                    "color":[(n%7) as f32/7.,(n%11) as f32/11.,(n%5) as f32/5.,(n%9) as f32/8.]
                })
            })
            .collect();
        let doc = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"nv12","width":258,"height":130,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,"seed":0,"background":[0.03,0.3,0.6,0.5],"fonts":[],"layers":layers});
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let rgba = renderer.render(&scene, 0).unwrap();
        let prepared = renderer.prepare_frame(&scene, 1).unwrap();
        let crate::VideoOutput::Native(output) =
            renderer.submit_video_prepared(&scene, &prepared).unwrap()
        else {
            panic!("expected native surface")
        };
        let pixel = output.into_pixel().unwrap();
        let lut = crate::bt709_transfer_table();
        let (w, h) = (258usize, 130usize);
        let mut expected = vec![0u8; w * h * 3 / 2];
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let (mut u, mut v) = (0., 0.);
                for i in [
                    y * w + x,
                    y * w + x + 1,
                    (y + 1) * w + x,
                    (y + 1) * w + x + 1,
                ] {
                    let p = &rgba.rgba[4 * i..4 * i + 4];
                    let [r, g, b] = [0, 1, 2].map(|c| lut[p[3] as usize * 256 + p[c] as usize]);
                    let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    expected[i] = (16. + 219. * l).round() as u8;
                    u += (b - l) / 1.8556;
                    v += (r - l) / 1.5748;
                }
                let i = (h + y / 2) * w + x;
                expected[i] = (128. + 56. * u).round() as u8;
                expected[i + 1] = (128. + 56. * v).round() as u8;
            }
        }
        let read_planes = |pixel: CFRetained<CVPixelBuffer>| {
            let mut actual = Vec::new();
            // SAFETY: the writer has completed and both plane strides are checked while locked.
            unsafe {
                let flags = CVPixelBufferLockFlags::empty();
                assert_eq!(CVPixelBufferLockBaseAddress(&pixel, flags), 0);
                for plane in 0..2 {
                    let p = CVPixelBufferGetBaseAddressOfPlane(&pixel, plane).cast::<u8>();
                    let stride = CVPixelBufferGetBytesPerRowOfPlane(&pixel, plane);
                    assert!(
                        !p.is_null()
                            && stride >= w
                            && CVPixelBufferGetHeightOfPlane(&pixel, plane) >= h >> plane
                    );
                    for row in 0..(h >> plane) {
                        actual
                            .extend_from_slice(std::slice::from_raw_parts(p.add(row * stride), w));
                    }
                }
                assert_eq!(CVPixelBufferUnlockBaseAddress(&pixel, flags), 0);
            }
            actual
        };
        let actual = read_planes(pixel);
        let direct = renderer.gpu_profile_counters()["direct_nv12_frames"];
        eprintln!("direct NV12 surfaces: {direct}");
        // Force the packed path on the same renderer, with identical inputs.
        renderer
            .gpu
            .as_mut()
            .unwrap()
            .video
            .as_mut()
            .unwrap()
            .direct = None;
        let crate::VideoOutput::Native(packed) =
            renderer.submit_video_prepared(&scene, &prepared).unwrap()
        else {
            panic!("expected packed surface");
        };
        assert_eq!(
            renderer.gpu_profile_counters()["direct_nv12_frames"],
            direct
        );
        let reference = read_planes(packed.into_pixel().unwrap());
        // Check the portable planar path against both native layouts, including row padding.
        let crate::VideoOutput::Yuv420(ticket) =
            renderer.submit_yuv420_prepared(&scene, &prepared).unwrap()
        else {
            panic!("expected planar surface");
        };
        let planar = ticket.wait().unwrap();
        assert_eq!(planar.len(), actual.len());
        assert_eq!(planar[..w * h], actual[..w * h]);
        for (i, pair) in actual[w * h..].chunks_exact(2).enumerate() {
            assert_eq!([planar[w * h + i], planar[w * h * 5 / 4 + i]], pair);
        }
        assert_eq!(
            actual.iter().zip(&reference).position(|(x, y)| x != y),
            None
        );
        let errors = actual
            .iter()
            .zip(&expected)
            .map(|(a, b)| a.abs_diff(*b))
            .collect::<Vec<_>>();
        let max = errors.iter().max().unwrap();
        let changed = errors.iter().filter(|&&e| e > 0).count();
        eprintln!(
            "NV12: {changed}/{} samples changed, max {max}",
            errors.len()
        );
        assert!(*max <= 1 && changed * 1000 < errors.len());
        assert_eq!(renderer.gpu_profile_counters()["native_nv12_frames"], 2);
    }
}
