// Each slot has exactly one map operation. Either the writer consumes it first,
// or the producer materializes it before recycling the slot (including dropped tickets).
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

type Output = Result<Arc<Vec<u8>>, RenderError>;
type Read = Box<dyn FnOnce() -> Output + Send>;
enum State {
    Mapping(Read),
    Ready(Output),
    Taken,
}

#[derive(Clone)]
pub(super) struct Pending(Arc<Mutex<State>>);

impl Pending {
    fn resolve(&self, consume: bool) -> Option<Output> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, State::Mapping(_)) {
            if let State::Mapping(map) = std::mem::replace(&mut *state, State::Taken) {
                *state = State::Ready(map());
            }
        }
        if consume && let State::Ready(output) = std::mem::replace(&mut *state, State::Taken) {
            return Some(output);
        }
        None
    }

    pub(super) fn drain(self) {
        self.resolve(false);
    }
}

fn account(counter: &AtomicU64, start: Instant) {
    counter.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
}

impl GpuRenderer {
    pub(super) fn drain_slots(&mut self) {
        for pending in self.maps.iter_mut().filter_map(Option::take) {
            pending.drain();
        }
        self.extra_staging = None;
    }

    pub(super) fn select_slot(&mut self, deferred: bool, planar: bool) {
        let target = self.resources.as_ref().unwrap();
        let bytes = if planar {
            planar::size(target.width, target.height)
        } else {
            target.readback_capacity
        };
        // Materialize outstanding tickets with their original layout before resizing.
        if target.staging.as_ref().is_none_or(|b| b.size() != bytes) {
            self.drain_slots();
            let target = self.resources.as_mut().unwrap();
            target.staging = None;
            target.staging = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("rve-readback"),
                size: bytes,
                mapped_at_creation: false,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            }));
        }
        // Reserve only when admission leaves room. A large export keeps its original limit.
        if deferred
            && self.maps[0].is_some()
            && bytes <= 32 * 1024 * 1024
            && self.peak_owned_bytes.saturating_add(bytes) <= MAX_OWNED_GPU_BYTES
        {
            let second = self.extra_staging.get_or_insert_with(|| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("rve-second-readback"),
                    size: bytes,
                    mapped_at_creation: false,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                })
            });
            self.peak_owned_bytes += bytes;
            let target = self.resources.as_mut().unwrap();
            std::mem::swap(second, target.staging.as_mut().unwrap());
            self.maps.swap(0, 1);
            if self.maps[1].is_some() {
                self.profile.pipelined_submissions += 1;
            }
        } else {
            self.drain_slots();
        }
        if let Some(previous) = self.maps[0].take() {
            previous.drain();
        }
    }

    pub(super) fn map_output(
        &mut self,
        submission: wgpu::SubmissionIndex,
        deferred: bool,
        update: Option<planar::Update>,
    ) -> Result<crate::VideoOutput, RenderError> {
        let target = self.resources.as_ref().unwrap();
        let (width, height, padded_row) = (target.width, target.height, target.padded_row);
        let staging = target.staging.as_ref().unwrap().clone();
        let device = self.device.clone();
        let wait = self.profile.readback_wait_ns.clone();
        let copy = self.profile.readback_copy_ns.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        // Only map the bytes the last GPU pass actually populated.
        let planar = update.is_some();
        let bytes = update
            .as_ref()
            .map_or_else(|| staging.size(), planar::Update::bytes);
        // A reverse-order wait needs the immediately preceding update. Slot
        // recycling drains older maps, so this dependency chain stays bounded.
        let previous = if planar { self.maps[1].clone() } else { None };
        if bytes != 0 {
            staging
                .slice(..bytes)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(result);
                });
        }
        let map = move || {
            if let Some(previous) = previous {
                previous.drain();
            }
            let start = Instant::now();
            let result = (|| {
                device
                    .poll(wgpu::PollType::Wait {
                        submission_index: Some(submission),
                        timeout: Some(Duration::from_secs(30)),
                    })
                    .map_err(gpu_error)?;
                if bytes == 0 {
                    account(&wait, start);
                    return update.unwrap().finish(&[], width, height);
                }
                rx.recv_timeout(Duration::from_secs(1))
                    .map_err(gpu_error)?
                    .map_err(gpu_error)?;
                account(&wait, start);
                let start = Instant::now();
                let slice = staging.slice(..bytes);
                let mapped = slice.get_mapped_range().map_err(gpu_error)?;
                let bytes = if let Some(update) = update {
                    update.finish(&mapped, width, height)?
                } else {
                    Arc::new(copy_staging_to_rgba(&mapped, width, height, padded_row))
                };
                account(&copy, start);
                Ok(bytes)
            })();
            if bytes != 0 {
                staging.unmap();
            }
            result
        };
        let read: Read = if !deferred {
            let bytes = map()?;
            Box::new(move || Ok(bytes))
        } else {
            self.profile.async_maps += u64::from(bytes != 0);
            let pending = Pending(Arc::new(Mutex::new(State::Mapping(Box::new(map)))));
            self.maps[0] = Some(pending.clone());
            Box::new(move || {
                pending
                    .resolve(true)
                    .unwrap_or_else(|| Err(gpu_error("readback already consumed")))
            })
        };
        if planar {
            Ok(crate::VideoOutput::Yuv420(crate::Yuv420Ticket(read)))
        } else {
            Ok(crate::VideoOutput::Rgba(crate::FrameTicket(Box::new(
                move || {
                    Ok(Frame {
                        width,
                        height,
                        rgba: Arc::unwrap_or_clone(read()?),
                    })
                },
            ))))
        }
    }
}
