//! Two-source GPU transition preview using the renderer's existing device.
use super::{GpuRenderer, MAX_OWNED_GPU_BYTES, gpu_error};
use crate::{Frame, RenderError, TransitionColors, TransitionKind};
use std::{sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;

impl GpuRenderer {
    pub(crate) fn transition(
        &mut self,
        from: &Frame,
        to: &Frame,
        progress: f32,
        kind: TransitionKind,
        colors: TransitionColors,
    ) -> Result<Frame, RenderError> {
        // Packed RGBA storage words are currently verified only on little-endian hosts.
        if cfg!(target_endian = "big") {
            return Err(RenderError::Gpu(
                "GPU transition requires a little-endian host".into(),
            ));
        }
        let bytes = u64::try_from(crate::transition::validate(from, to, progress)?)
            .map_err(|_| RenderError::ResourceLimit("transition bytes"))?;
        let limits = self.device.limits();
        let gx = from.width.div_ceil(8);
        let gy = from.height.div_ceil(8);
        // Include the shared noise table and its upload staging in the transient budget.
        let noise_bytes = if matches!(
            kind,
            TransitionKind::RidgedBurn | TransitionKind::SwirlVortex
        ) {
            crate::transition_noise::TABLE_BYTES
        } else {
            4
        };
        let transient = bytes
            .checked_mul(6)
            .and_then(|n| n.checked_add(64))
            .and_then(|n| n.checked_add(noise_bytes.checked_mul(2)?))
            .ok_or(RenderError::ResourceLimit("GPU transition memory overflow"))?;
        let resident = self
            .live_target_bytes
            .saturating_add(self.auxiliary_bytes())
            .saturating_add(self.asset_footprint().slots_and_staging())
            .saturating_add(self.backend_reserved_bytes);
        let peak = resident
            .checked_add(transient)
            .ok_or(RenderError::ResourceLimit("GPU transition memory overflow"))?;
        if bytes > limits.max_buffer_size
            || bytes > limits.max_storage_buffer_binding_size
            || noise_bytes > limits.max_buffer_size
            || noise_bytes > limits.max_storage_buffer_binding_size
            || limits.max_storage_buffers_per_shader_stage < 4
            || gx > limits.max_compute_workgroups_per_dimension
            || gy > limits.max_compute_workgroups_per_dimension
            || peak > MAX_OWNED_GPU_BYTES
        {
            return Err(RenderError::ResourceLimit(
                "GPU transition frame or device budget",
            ));
        }
        self.peak_owned_bytes = self.peak_owned_bytes.max(peak);
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        // Pass the validated workgroup dimensions together to the dispatch.
        let result = self.flash_inner((from, to), progress, kind, colors, bytes, [gx, gy]);
        if let Some(error) = pollster::block_on(scope.pop()) {
            // A failed pipeline must not be reused on a later transition.
            self.transition_pipeline = None;
            return Err(gpu_error(error));
        }
        result
    }

    fn flash_inner(
        &mut self,
        sources: (&Frame, &Frame),
        progress: f32,
        kind: TransitionKind,
        colors: TransitionColors,
        bytes: u64,
        workgroups: [u32; 2],
    ) -> Result<Frame, RenderError> {
        let (from, to) = sources;
        if self.transition_pipeline.is_none() {
            let shader = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("rve-flash-transition"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("flash_transition.wgsl").into()),
                });
            self.transition_pipeline = Some(self.device.create_compute_pipeline(
                &wgpu::ComputePipelineDescriptor {
                    label: Some("rve-flash-transition"),
                    layout: None,
                    module: &shader,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    cache: None,
                },
            ));
        }
        let input = |label, data: &[u8]| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: data,
                    usage: wgpu::BufferUsages::STORAGE,
                })
        };
        let a = input("rve-transition-from", &from.rgba);
        let b = input("rve-transition-to", &to.rgba);
        let output = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-transition-result"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-transition-readback"),
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let effect = match kind {
            TransitionKind::FlashThroughWhite => 0,
            TransitionKind::ChromaticSplit => 1,
            TransitionKind::WhipPan => 2,
            TransitionKind::CinematicZoom => 3,
            TransitionKind::GravitationalLens => 4,
            TransitionKind::SdfIris => 5,
            TransitionKind::RippleWaves => 6,
            TransitionKind::LightLeak => 7,
            TransitionKind::Crossfade => 8,
            TransitionKind::RidgedBurn => 9,
            TransitionKind::SwirlVortex => 10,
        };
        let dummy = [0.0_f32];
        let noise = if matches!(
            kind,
            TransitionKind::RidgedBurn | TransitionKind::SwirlVortex
        ) {
            crate::transition_noise::lattice()
                .ok_or(RenderError::ResourceLimit("transition noise lattice"))?
        } else {
            &dummy
        };
        let noise_buffer = input("rve-transition-noise", bytemuck::cast_slice(noise));
        // Three padded vec4s keep WGSL uniform offsets aligned on all supported adapters.
        let params = [
            from.width,
            from.height,
            progress.to_bits(),
            effect,
            colors.accent[0].to_bits(),
            colors.accent[1].to_bits(),
            colors.accent[2].to_bits(),
            0,
            colors.dark[0].to_bits(),
            colors.dark[1].to_bits(),
            colors.dark[2].to_bits(),
            0,
            colors.bright[0].to_bits(),
            colors.bright[1].to_bits(),
            colors.bright[2].to_bits(),
            0,
        ];
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rve-transition-parameters"),
                contents: bytemuck::cast_slice(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let pipeline = self
            .transition_pipeline
            .as_ref()
            .ok_or_else(|| RenderError::Gpu("missing transition pipeline".into()))?;
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rve-transition-bindings"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: a.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: noise_buffer.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rve-transition"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("rve-transition"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(workgroups[0], workgroups[1], 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, bytes);
        let submission = self.queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (sender, receiver) = mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        if let Err(error) = self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(30)),
        }) {
            staging.unmap();
            return Err(gpu_error(error));
        }
        if let Err(error) = receiver
            .recv_timeout(Duration::from_secs(1))
            .map_err(gpu_error)
            .and_then(|value| value.map_err(gpu_error))
        {
            staging.unmap();
            return Err(error);
        }
        let mapped = match slice.get_mapped_range() {
            Ok(value) => value,
            Err(error) => {
                staging.unmap();
                return Err(gpu_error(error));
            }
        };
        let mut rgba = Vec::new();
        if rgba.try_reserve_exact(mapped.len()).is_err() {
            drop(mapped);
            staging.unmap();
            return Err(RenderError::ResourceLimit("transition readback allocation"));
        }
        rgba.extend_from_slice(&mapped);
        drop(mapped);
        staging.unmap();
        self.readback_count += 1;
        Ok(Frame {
            width: from.width,
            height: from.height,
            rgba,
        })
    }
}
