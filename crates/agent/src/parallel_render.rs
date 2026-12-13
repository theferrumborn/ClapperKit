//! Bounded multi-threaded CPU frame rendering pool with deterministic frame ordering.

use crate::{AgentError, ErrorCode};
use rve_media::{FrameSource, FrameSourceStats, MediaError};
use rve_project::Project;
use rve_render::{Backend, Frame, RenderDiagnostics, Renderer};
use rve_scene::Scene;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};

struct PoolState {
    start_frame: u64,
    next_to_claim: u64,
    end_frame: u64,
    consumed_until: u64,
    max_in_flight: u64,
    active_workers: usize,
    ready: BTreeMap<u64, Result<(Frame, Option<RenderDiagnostics>), MediaError>>,
    abort: bool,
}

struct WorkerExitGuard {
    shared: Arc<(Mutex<PoolState>, Condvar)>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.active_workers = state.active_workers.saturating_sub(1);
            cvar.notify_all();
        }
    }
}

/// Renders CPU frames across a bounded worker pool while delivering them in exact order.
pub struct ParallelCpuFrameSource {
    shared: Arc<(Mutex<PoolState>, Condvar)>,
    workers: Vec<JoinHandle<()>>,
    stats: FrameSourceStats,
    identity: [u8; 32],
    cancel: Arc<AtomicBool>,
}

impl ParallelCpuFrameSource {
    pub fn new(
        project: &Project,
        range: Range<u64>,
        worker_count: usize,
        cancel: &AtomicBool,
    ) -> Result<Self, AgentError> {
        let worker_count = worker_count.clamp(1, 32);
        let scene = Arc::new(project.scene.clone());
        let inputs = project.render_inputs.clone();
        // Validate renderer construction eagerly on the caller before spawning threads.
        let mut probe = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu)
            .map_err(|error| AgentError::new(ErrorCode::Render, error))?;
        let identity = *blake3::hash(project.content_hash.as_bytes()).as_bytes();
        let _ = &mut probe;

        let initially_cancelled = cancel.load(Ordering::Acquire);
        let shared = Arc::new((
            Mutex::new(PoolState {
                start_frame: range.start,
                next_to_claim: range.start,
                end_frame: range.end,
                consumed_until: range.start,
                max_in_flight: (worker_count as u64).saturating_mul(2).max(2),
                active_workers: if initially_cancelled { 0 } else { worker_count },
                ready: BTreeMap::new(),
                abort: initially_cancelled,
            }),
            Condvar::new(),
        ));
        let local_cancel = Arc::new(AtomicBool::new(initially_cancelled));

        let mut workers = Vec::with_capacity(worker_count);
        for index in 0..if initially_cancelled { 0 } else { worker_count } {
            let shared = Arc::clone(&shared);
            let scene = Arc::clone(&scene);
            let inputs = inputs.clone();
            let local_cancel = Arc::clone(&local_cancel);
            let handle = thread::Builder::new()
                .name(format!("rve-cpu-render-{index}"))
                .spawn(move || {
                    let _exit_guard = WorkerExitGuard {
                        shared: Arc::clone(&shared),
                    };
                    let mut renderer = match Renderer::new_with_inputs(&scene, inputs, Backend::Cpu)
                    {
                        Ok(renderer) => renderer,
                        Err(error) => {
                            let (lock, cvar) = &*shared;
                            if let Ok(mut state) = lock.lock() {
                                state.abort = true;
                                let slot = state.consumed_until;
                                state
                                    .ready
                                    .insert(slot, Err(MediaError::Render(error.to_string())));
                                cvar.notify_all();
                            }
                            return;
                        }
                    };
                    loop {
                        let frame_index = {
                            let (lock, cvar) = &*shared;
                            let mut state = match lock.lock() {
                                Ok(guard) => guard,
                                Err(_) => return,
                            };
                            while !state.abort
                                && !local_cancel.load(Ordering::Acquire)
                                && state.next_to_claim < state.end_frame
                                && state.next_to_claim
                                    >= state.consumed_until.saturating_add(state.max_in_flight)
                            {
                                state = match cvar.wait(state) {
                                    Ok(guard) => guard,
                                    Err(_) => return,
                                };
                            }
                            if state.abort
                                || local_cancel.load(Ordering::Acquire)
                                || state.next_to_claim >= state.end_frame
                            {
                                return;
                            }
                            let claimed = state.next_to_claim;
                            state.next_to_claim += 1;
                            claimed
                        };
                        let outcome = renderer
                            .render(&scene, frame_index)
                            .map(|frame| (frame, renderer.last_render_diagnostics()))
                            .map_err(|error| MediaError::Render(error.to_string()));
                        let failed = outcome.is_err();
                        let (lock, cvar) = &*shared;
                        if let Ok(mut state) = lock.lock() {
                            if failed {
                                state.abort = true;
                            }
                            state.ready.insert(frame_index, outcome);
                            cvar.notify_all();
                        }
                        if failed {
                            return;
                        }
                    }
                })
                .map_err(|error| AgentError::new(ErrorCode::Internal, error))?;
            workers.push(handle);
        }

        let stats = FrameSourceStats {
            identity: Some(identity),
            ..Default::default()
        };
        Ok(Self {
            shared,
            workers,
            stats,
            identity,
            cancel: local_cancel,
        })
    }

    pub fn backend(&self) -> &'static str {
        "cpu-linear-v1"
    }

    pub fn gpu_adapter_info(&self) -> Option<&str> {
        None
    }

    pub fn identity(&self) -> [u8; 32] {
        self.identity
    }

    pub fn signal_cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.abort = true;
            cvar.notify_all();
        }
    }
}

impl Drop for ParallelCpuFrameSource {
    fn drop(&mut self) {
        self.signal_cancel();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

impl FrameSource for ParallelCpuFrameSource {
    fn frame(&mut self, _scene: &Scene, index: u64) -> Result<Frame, MediaError> {
        let outcome = {
            let (lock, cvar) = &*self.shared;
            let mut state = lock
                .lock()
                .map_err(|_| MediaError::Render("parallel CPU render lock poisoned".into()))?;
            loop {
                if let Some(result) = state.ready.remove(&index) {
                    state.consumed_until = state.consumed_until.max(index.saturating_add(1));
                    cvar.notify_all();
                    break result;
                }
                if index < state.start_frame || index >= state.end_frame {
                    break Err(MediaError::Render(format!(
                        "parallel CPU render requested frame {index} outside {}..{}",
                        state.start_frame, state.end_frame
                    )));
                }
                if state.abort || self.cancel.load(Ordering::Acquire) {
                    // Surface any stored worker error first.
                    if let Some((_, Err(error))) =
                        state.ready.iter().find(|(_, item)| item.is_err())
                    {
                        break Err(MediaError::Render(error.to_string()));
                    }
                    break Err(MediaError::Cancelled);
                }
                if state.active_workers == 0 {
                    break Err(MediaError::Render(format!(
                        "parallel CPU render workers exited before producing frame {index}"
                    )));
                }
                state = cvar
                    .wait(state)
                    .map_err(|_| MediaError::Render("parallel CPU render wait poisoned".into()))?;
            }
        };
        let (frame, diagnostics) = outcome?;
        if let Some(diagnostics) = diagnostics {
            self.stats.record_render(diagnostics)?;
        }
        self.stats.frames_requested = self
            .stats
            .frames_requested
            .checked_add(1)
            .ok_or(MediaError::Overflow)?;
        Ok(frame)
    }

    fn source_stats(&self) -> FrameSourceStats {
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parallel_cpu_render_matches_single_thread_bit_for_bit() {
        let scene_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/effects-study/scene.json");
        let project = Project::open(&scene_path).unwrap();
        let mut serial =
            Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
                .unwrap();
        let cancel = AtomicBool::new(false);
        let mut parallel = ParallelCpuFrameSource::new(&project, 0..8, 4, &cancel).unwrap();
        for frame in 0..8 {
            let expected = serial.render(&project.scene, frame).unwrap();
            let actual = parallel.frame(&project.scene, frame).unwrap();
            assert_eq!(actual.width, expected.width);
            assert_eq!(actual.height, expected.height);
            assert_eq!(actual.rgba, expected.rgba, "frame {frame}");
        }
        assert_eq!(parallel.source_stats().frames_requested, 8);
    }
}
