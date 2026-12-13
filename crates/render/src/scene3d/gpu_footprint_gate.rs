//! Submission gate for experimental filtered GPU frames.
// A frame stays inaccessible while its footprint error readback is pending or rejected.
use super::gpu_footprint_upload::GpuFootprintUpload3d;
use std::{sync::mpsc, time::Duration};

// This models the small readback object and driver overhead, not physical allocation.
const METADATA_ALLOWANCE: u64 = 4096;
const READBACK_BYTES: u64 = 4;
const COPY_WORK: u64 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateError3d {
    Budget,
    Device,
    Map,
    Status,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct GateHeadroom3d {
    pub resource_bytes: u64,
    pub metadata_bytes: u64,
    pub work: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GateReceipt3d {
    pub resource_bytes: u64,
    pub metadata_bytes: u64,
    pub work: u64,
}

// These owners retain the entire caller-owned frame and footprint resources until
// submission is checked. The caller separately accounts for the frame owner.
#[must_use = "submit and check the status before using the output"]
pub(crate) struct PendingFootprintFrame3d<T> {
    upload: GpuFootprintUpload3d,
    frame: T,
    commands: wgpu::CommandBuffer,
    readback: wgpu::Buffer,
    receipt: GateReceipt3d,
}
#[must_use = "poll this submission until the GPU status has been verified"]
pub(crate) struct SubmittedFootprintFrame3d<T> {
    upload: GpuFootprintUpload3d,
    frame: T,
    readback: wgpu::Buffer,
    submission: wgpu::SubmissionIndex,
    callback: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    verified: bool,
    rejected: Option<GateError3d>,
    receipt: GateReceipt3d,
}
pub(crate) struct VerifiedFootprintFrame3d<T> {
    // Keep the GPU resources live with the validated output owner.
    _upload: GpuFootprintUpload3d,
    frame: T,
    receipt: GateReceipt3d,
}

impl<T> PendingFootprintFrame3d<T> {
    // Caller also charges the upload, output, command resources and frame work.
    pub(super) fn preflight(
        device: &wgpu::Device,
        headroom: GateHeadroom3d,
    ) -> Result<GateReceipt3d, GateError3d> {
        let receipt = GateReceipt3d {
            resource_bytes: METADATA_ALLOWANCE + READBACK_BYTES,
            metadata_bytes: METADATA_ALLOWANCE,
            work: COPY_WORK,
        };
        if device.limits().max_buffer_size < READBACK_BYTES
            || receipt.resource_bytes > headroom.resource_bytes
            || receipt.metadata_bytes > headroom.metadata_bytes
            || receipt.work > headroom.work
        {
            return Err(GateError3d::Budget);
        }
        Ok(receipt)
    }
    // The recorded commands must use this exact upload's status buffer.
    pub(super) fn new(
        device: &wgpu::Device,
        upload: GpuFootprintUpload3d,
        frame: T,
        commands: wgpu::CommandBuffer,
        headroom: GateHeadroom3d,
    ) -> Result<Self, GateError3d> {
        let receipt = Self::preflight(device, headroom)?;
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("native-footprint-gate-readback"),
            size: READBACK_BYTES,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let v = pollster::block_on(validation.pop());
        let o = pollster::block_on(oom.pop());
        if v.is_some() || o.is_some() {
            return Err(GateError3d::Device);
        }
        Ok(Self {
            upload,
            frame,
            commands,
            readback,
            receipt,
        })
    }
    // Device and queue must be the same pair that created the frame resources.
    pub(crate) fn submit(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> SubmittedFootprintFrame3d<T> {
        // The copy follows every recorded draw in the same queue submission.
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("native-footprint-status-copy"),
        });
        encoder.copy_buffer_to_buffer(
            self.upload.error_status(),
            0,
            &self.readback,
            0,
            READBACK_BYTES,
        );
        let submission = queue.submit([self.commands, encoder.finish()]);
        let (send, callback) = mpsc::sync_channel(1);
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        SubmittedFootprintFrame3d {
            upload: self.upload,
            frame: self.frame,
            readback: self.readback,
            submission,
            callback,
            verified: false,
            rejected: None,
            receipt: self.receipt,
        }
    }
}
impl<T> SubmittedFootprintFrame3d<T> {
    // A timeout is a live pending job: retain this owner and poll the same submission again.
    pub(crate) fn poll(
        &mut self,
        device: &wgpu::Device,
        timeout: Duration,
    ) -> Result<bool, GateError3d> {
        if let Some(error) = self.rejected {
            return Err(error);
        }
        if self.verified {
            return Ok(true);
        }
        match device.poll(wgpu::PollType::Wait {
            submission_index: Some(self.submission.clone()),
            timeout: Some(timeout),
        }) {
            Ok(_) => {}
            Err(wgpu::PollError::Timeout) => return Ok(false),
            Err(_) => return Err(GateError3d::Device),
        }
        match self.callback.try_recv() {
            Err(mpsc::TryRecvError::Empty) => Ok(false),
            Err(mpsc::TryRecvError::Disconnected) | Ok(Err(_)) => {
                self.rejected = Some(GateError3d::Map);
                Err(GateError3d::Map)
            }
            Ok(Ok(())) => {
                let mapped = match self.readback.slice(..).get_mapped_range() {
                    Ok(mapped) => mapped,
                    Err(_) => {
                        self.rejected = Some(GateError3d::Map);
                        return Err(GateError3d::Map);
                    }
                };
                let valid = GpuFootprintUpload3d::validate_status(&mapped).is_ok();
                drop(mapped);
                self.readback.unmap();
                if !valid {
                    self.rejected = Some(GateError3d::Status);
                    return Err(GateError3d::Status);
                }
                self.verified = true;
                Ok(true)
            }
        }
    }
    // Pending/rejected states return ownership instead of exposing the output.
    // Keeping the owner inline avoids an extra unbudgeted heap allocation.
    #[allow(clippy::result_large_err)]
    pub(crate) fn into_verified(self) -> Result<VerifiedFootprintFrame3d<T>, Self> {
        if !self.verified {
            return Err(self);
        }
        Ok(VerifiedFootprintFrame3d {
            _upload: self.upload,
            frame: self.frame,
            receipt: self.receipt,
        })
    }
}
impl<T> VerifiedFootprintFrame3d<T> {
    pub(crate) fn frame(&self) -> &T {
        &self.frame
    }
    pub(super) fn receipt(&self) -> GateReceipt3d {
        self.receipt
    }
}

#[cfg(test)]
#[path = "gpu_footprint_gate_tests.rs"]
mod tests;
