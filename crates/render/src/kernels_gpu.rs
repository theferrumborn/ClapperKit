//! A separate binding ABI for explicitly trusted host-registered WGSL kernels.
use crate::RenderError;
use crate::kernels::{KERNEL_UNIFORM_BYTES, KernelContext, RegisteredKernel};

pub(crate) struct GpuKernel {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    kernel: RegisteredKernel,
}

impl GpuKernel {
    pub(crate) fn retained_bytes(&self) -> u64 {
        std::mem::size_of::<Self>() as u64 + self.kernel.retained_bytes()
    }

    pub(crate) fn new(
        device: &wgpu::Device,
        kernel: &RegisteredKernel,
    ) -> Result<Self, RenderError> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rve-host-kernel-layout"),
            entries: &[
                storage(0, true),
                storage(1, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rve-host-kernel-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&kernel.spec().id),
            source: wgpu::ShaderSource::Wgsl(kernel.wgsl_source().into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(&kernel.spec().id),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("kernel_main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(RenderError::Kernel(format!(
                "WGSL compilation of {} failed: {error}",
                kernel.spec().id
            )));
        }
        Ok(Self {
            pipeline,
            layout,
            kernel: kernel.clone(),
        })
    }

    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Buffer,
        target: &wgpu::Buffer,
        context: &KernelContext,
        parameters: &[f32],
    ) -> Result<(), RenderError> {
        if context.width == 0
            || context.height == 0
            || parameters.len() > 16
            || parameters.iter().any(|value| !value.is_finite())
        {
            return Err(RenderError::Kernel(
                "invalid kernel GPU dimensions/parameters".into(),
            ));
        }
        self.kernel.validate_parameters(parameters)?;
        let context = KernelContext {
            tick: if self.kernel.spec().time_dependent {
                context.tick
            } else {
                0
            },
            ..*context
        };
        let expected_bytes = u64::from(context.width)
            .checked_mul(u64::from(context.height))
            .and_then(|pixels| pixels.checked_mul(16))
            .ok_or_else(|| RenderError::Kernel("kernel GPU byte count overflow".into()))?;
        if source == target {
            return Err(RenderError::Kernel(
                "kernel GPU source and target must be distinct".into(),
            ));
        }
        if source.size() < expected_bytes || target.size() < expected_bytes {
            return Err(RenderError::Kernel(
                "kernel GPU buffers are too small".into(),
            ));
        }
        let mut bytes = [0_u8; KERNEL_UNIFORM_BYTES];
        for (index, value) in [
            context.width,
            context.height,
            context.seed as u32,
            (context.seed >> 32) as u32,
            context.tick as u32,
            (context.tick >> 32) as u32,
        ]
        .into_iter()
        .enumerate()
        {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        for (index, value) in parameters.iter().enumerate() {
            bytes[32 + index * 4..36 + index * 4].copy_from_slice(&value.to_le_bytes());
        }
        // A mapped immutable uniform belongs to this command; later effects cannot overwrite it.
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rve-host-kernel-context"),
            size: KERNEL_UNIFORM_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: true,
        });
        uniform
            .slice(..)
            .get_mapped_range_mut()
            .map_err(|error| {
                RenderError::Kernel(format!("kernel uniform mapping failed: {error}"))
            })?
            .copy_from_slice(&bytes);
        uniform.unmap();
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rve-host-kernel-bindings"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: source.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: target.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("rve-host-kernel"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(context.width.div_ceil(8), context.height.div_ceil(8), 1);
        Ok(())
    }
}
