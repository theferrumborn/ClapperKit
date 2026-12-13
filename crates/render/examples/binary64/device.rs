#[path = "../../src/native_gpu.rs"]
mod native_gpu;

// A software adapter must never count as device verification.
pub fn open(label: &str) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), String> {
    native_gpu::open(false, |adapter| {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some(label),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        Ok((adapter, device, queue))
    })
}
