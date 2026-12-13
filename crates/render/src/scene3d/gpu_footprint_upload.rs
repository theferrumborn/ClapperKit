//! Bounded device buffers for pass-relative footprint indices and planes.
// The caller separately retains and charges the prepared scene and host pack.
use super::gpu_footprint_pack::GpuFootprintPack3d;
use std::mem::size_of;
use wgpu::util::DeviceExt;

const MAX_RESOURCE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 128 * 1024 * 1024;
const MAX_WORK: u64 = 1_000_000_000;
// Device allocator, bind groups and driver allocations are opaque; this is a model.
const BUFFER_OBJECT_ALLOWANCE: u64 = 4096;

#[derive(Debug, Clone, Copy)]
pub(super) struct FootprintHeadroom3d {
    pub resource_bytes: u64,
    pub metadata_bytes: u64,
    pub work: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FootprintReceipt3d {
    pub payload_bytes: u64,
    pub resource_bytes: u64,
    pub metadata_bytes: u64,
    pub work: u64,
    // An external preflight followed by create performs this scan twice.
    pub preflight_work: u64,
}
#[derive(Debug)]
pub(super) struct FootprintUploadError3d(&'static str);

struct FootprintPassBuffers3d {
    mapping: wgpu::Buffer,
    planes: wgpu::Buffer,
}
// Keep every resource alive until the commands consuming it have completed.
#[must_use = "retain GPU footprint buffers until GPU submission completes"]
pub(super) struct GpuFootprintUpload3d {
    passes: [Option<FootprintPassBuffers3d>; 4],
    error_status: wgpu::Buffer,
    receipt: FootprintReceipt3d,
    source: blake3::Hash,
}
fn add(a: u64, b: u64) -> Result<u64, FootprintUploadError3d> {
    a.checked_add(b)
        .ok_or(FootprintUploadError3d("arithmetic overflow"))
}
fn mul(a: u64, b: u64) -> Result<u64, FootprintUploadError3d> {
    a.checked_mul(b)
        .ok_or(FootprintUploadError3d("arithmetic overflow"))
}
impl GpuFootprintUpload3d {
    // Admission is allocation-free and accounts for a possible upload-sized copy.
    // The future draw caller must separately admit fragment-writable storage
    // capability, stage binding counts, and the status readback allocation.
    pub(super) fn preflight(
        device: &wgpu::Device,
        packed: &GpuFootprintPack3d,
        headroom: FootprintHeadroom3d,
    ) -> Result<FootprintReceipt3d, FootprintUploadError3d> {
        let limits = device.limits();
        let mut payload = 0u64;
        let mut buffers = 0u64;
        for i in 0..4 {
            let Some((mapping, planes)) = packed.pass(i) else {
                break;
            };
            for bytes in [mul(mapping.len() as u64, 4)?, mul(planes.len() as u64, 16)?] {
                if bytes == 0
                    || bytes > limits.max_buffer_size
                    || bytes > limits.max_storage_buffer_binding_size
                {
                    return Err(FootprintUploadError3d("device buffer limit"));
                }
                payload = add(payload, bytes)?;
                buffers = add(buffers, 1)?;
            }
        }
        if buffers == 0 {
            return Err(FootprintUploadError3d("empty pass set"));
        }
        // One additional four-byte atomic status buffer belongs to this owner;
        // any readback buffer is separately allocated and charged by the caller.
        payload = add(payload, 4)?;
        buffers = add(buffers, 1)?;
        let metadata = add(
            size_of::<Self>() as u64,
            mul(buffers, BUFFER_OBJECT_ALLOWANCE)?,
        )?;
        let resource_bytes = add(mul(payload, 2)?, metadata)?;
        let preflight_work = add(128, mul(buffers, 16)?)?;
        let work = add(preflight_work, mul(payload, 2)?)?;
        if resource_bytes > headroom.resource_bytes.min(MAX_RESOURCE_BYTES)
            || metadata > headroom.metadata_bytes.min(MAX_METADATA_BYTES)
            || work > headroom.work.min(MAX_WORK)
        {
            return Err(FootprintUploadError3d("resource budget"));
        }
        Ok(FootprintReceipt3d {
            payload_bytes: payload,
            resource_bytes,
            metadata_bytes: metadata,
            work,
            preflight_work,
        })
    }

    pub(super) fn create(
        device: &wgpu::Device,
        packed: &GpuFootprintPack3d,
        headroom: FootprintHeadroom3d,
    ) -> Result<Self, FootprintUploadError3d> {
        let receipt = Self::preflight(device, packed, headroom)?;
        // Capture driver validation and allocation failures before returning the owner.
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut passes: [Option<FootprintPassBuffers3d>; 4] = std::array::from_fn(|_| None);
        for (i, slot) in passes.iter_mut().enumerate() {
            let Some((mapping, planes)) = packed.pass(i) else {
                break;
            };
            let make = |contents| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("native-3d-footprint-storage"),
                    contents,
                    usage: wgpu::BufferUsages::STORAGE,
                })
            };
            *slot = Some(FootprintPassBuffers3d {
                mapping: make(bytemuck::cast_slice(mapping)),
                planes: make(bytemuck::cast_slice(planes)),
            });
        }
        // Each frame receives a fresh, explicitly zero-initialized sticky flag.
        let error_status = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("native-3d-footprint-error"),
            contents: &[0; 4],
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        });
        let validation_error = pollster::block_on(validation.pop());
        let oom_error = pollster::block_on(oom.pop());
        if validation_error.is_some() || oom_error.is_some() {
            return Err(FootprintUploadError3d("device allocation or validation"));
        }
        Ok(Self {
            passes,
            error_status,
            receipt,
            source: packed.source(),
        })
    }
    pub(super) fn pass(&self, index: usize) -> Option<(&wgpu::Buffer, &wgpu::Buffer)> {
        self.passes
            .get(index)?
            .as_ref()
            .map(|v| (&v.mapping, &v.planes))
    }
    pub(super) fn receipt(&self) -> FootprintReceipt3d {
        self.receipt
    }
    pub(super) fn source(&self) -> blake3::Hash {
        self.source
    }
    pub(super) fn error_status(&self) -> &wgpu::Buffer {
        &self.error_status
    }
    // The caller copies the flag after all draws and checks it after the same
    // submission completes; nonzero or malformed data invalidates the frame.
    pub(super) fn validate_status(bytes: &[u8]) -> Result<(), FootprintUploadError3d> {
        let bytes: [u8; 4] = bytes
            .try_into()
            .map_err(|_| FootprintUploadError3d("status length"))?;
        if u32::from_le_bytes(bytes) != 0 {
            return Err(FootprintUploadError3d("invalid GPU texture footprint"));
        }
        Ok(())
    }
}
