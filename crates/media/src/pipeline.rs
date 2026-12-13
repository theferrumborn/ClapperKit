// A bounded bridge keeps rendering and callbacks on the caller while encoding runs separately.
use super::*;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread;

const POLL: Duration = Duration::from_millis(2);

// This counter is inspected only by the isolated slow-sink regression child.
#[cfg(test)]
static TEST_QUEUE_RECEIVES: AtomicU64 = AtomicU64::new(0);

struct ProducedFrame {
    index: u64,
    frame: Frame,
    stats: FrameSourceStats,
}

struct QueuedSource<'a> {
    frames: Receiver<ProducedFrame>,
    abort: &'a AtomicBool,
    stats: FrameSourceStats,
}

impl FrameSource for QueuedSource<'_> {
    fn frame(&mut self, _scene: &Scene, index: u64) -> Result<Frame, MediaError> {
        // The caller closes its sole sender before joining, even on unwind.
        check_cancel(self.abort)?;
        let produced = self.frames.recv().map_err(|_| MediaError::Cancelled)?;
        check_cancel(self.abort)?;
        if produced.index != index {
            return Err(MediaError::Render("pipeline frame order mismatch".into()));
        }
        #[cfg(test)]
        TEST_QUEUE_RECEIVES.fetch_add(1, Ordering::SeqCst);
        self.stats = produced.stats;
        Ok(produced.frame)
    }

    fn source_stats(&self) -> FrameSourceStats {
        self.stats
    }
}

// Dropping this guard also releases a worker when caller code unwinds.
struct AbortOnDrop<'a>(&'a AtomicBool);
impl Drop for AbortOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn forward_progress(
    sender: &SyncSender<ExportProgress>,
    abort: &AtomicBool,
    event: ExportProgress,
) {
    // The worker can only prepare a staged file. The caller drains the bounded
    // FIFO, checks cancellation and publishes after join, so a per-frame
    // acknowledgement would needlessly stall AV1 during the next GPU frame.
    if !abort.load(Ordering::Acquire) {
        // A full queue wakes immediately when the caller consumes or drops it.
        let _ = sender.send(event);
    }
}

/// Opt-in bounded overlap of caller-side frame production and worker-side AV1 encoding.
///
/// At most one produced frame is queued and another is held by the producer. The source
/// and progress callback remain on the calling thread and need not implement `Send`.
/// Stage timings may overlap; render_seconds measures source calls on the caller.
pub fn export_mp4_with_source_pipelined<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<ExportStats, MediaError> {
    export_mp4_with_source_pipelined_context_limit(
        scene,
        source,
        output,
        options,
        cancel,
        progress,
        MAX_ENCODER_CONTEXT_FRAMES,
    )
}

/// Bounded caller/encoder overlap with optional, explicit codec tuning.
#[allow(clippy::too_many_arguments)]
pub fn export_mp4_with_source_pipelined_tuned<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    tuning: &ExportTuning,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<ExportStats, MediaError> {
    export_mp4_with_source_pipelined_context_limit_tuned(
        scene,
        source,
        output,
        options,
        tuning,
        None,
        cancel,
        progress,
        MAX_ENCODER_CONTEXT_FRAMES,
    )
}

/// Bounded caller/encoder overlap while muxing the mixed PCM soundtrack.
#[allow(clippy::too_many_arguments)]
pub fn export_mp4_with_source_and_pcm_pipelined_tuned<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    pcm: &PcmAudio,
    output: &Path,
    options: &ExportOptions,
    tuning: &ExportTuning,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
) -> Result<ExportStats, MediaError> {
    export_mp4_with_source_pipelined_context_limit_tuned(
        scene,
        source,
        output,
        options,
        tuning,
        Some(pcm),
        cancel,
        progress,
        MAX_ENCODER_CONTEXT_FRAMES,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn export_mp4_with_source_pipelined_context_limit<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    cancel: &AtomicBool,
    progress: impl FnMut(ExportProgress),
    context_frame_limit: u64,
) -> Result<ExportStats, MediaError> {
    export_mp4_with_source_pipelined_context_limit_tuned(
        scene,
        source,
        output,
        options,
        &ExportTuning::default(),
        None,
        cancel,
        progress,
        context_frame_limit,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn export_mp4_with_source_pipelined_context_limit_tuned<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    tuning: &ExportTuning,
    pcm: Option<&PcmAudio>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(ExportProgress),
    context_frame_limit: u64,
) -> Result<ExportStats, MediaError> {
    let started = Instant::now();
    tuning.validate()?;
    let range = tuning.frame_range(scene.duration_frames)?;
    let frame_count = range.end - range.start;
    let fps = validate_export_frames(scene, options, frame_count)?;
    if let Some(pcm) = pcm {
        validate_pcm(
            pcm,
            frame_count,
            fps,
            tuning.requested_frame_range().is_some(),
        )?;
    }
    check_cancel(cancel)?;
    let abort = AtomicBool::new(false);
    let initial_stats = source.source_stats();
    thread::scope(|scope| {
        // Both endpoints must drop inside the scope before an implicit panic join.
        let (frame_tx, frame_rx) = mpsc::sync_channel::<ProducedFrame>(1);
        let (progress_tx, progress_rx) = mpsc::sync_channel::<ExportProgress>(2);
        // This guard must be dropped before scope waits for the worker during unwinding.
        let _abort_guard = AbortOnDrop(&abort);
        let worker_abort = &abort;
        let worker = scope.spawn(move || {
            let mut queued = QueuedSource {
                frames: frame_rx,
                abort: worker_abort,
                stats: initial_stats,
            };
            export_mp4_with_source_context_limit_tuned(
                scene,
                &mut queued,
                output,
                options,
                tuning,
                pcm,
                worker_abort,
                |event| forward_progress(&progress_tx, worker_abort, event),
                context_frame_limit,
            )
        });
        let mut produced = 0_u64;
        let mut pending = None;
        let mut source_time = Duration::ZERO;
        let mut caller_error = None;
        let mut saw_initial = false;
        let mut last_encoded = 0_u64;
        let mut peak_in_flight = 0_u64;
        loop {
            // Every queued progress event is delivered on the original caller thread.
            while let Ok(event) = progress_rx.try_recv() {
                last_encoded = event.frames_encoded;
                progress(event);
                saw_initial = true;
                if cancel.load(Ordering::Acquire) {
                    abort.store(true, Ordering::Release);
                    break;
                }
            }
            if cancel.load(Ordering::Acquire) {
                caller_error = Some(MediaError::Cancelled);
                abort.store(true, Ordering::Release);
                break;
            }
            if worker.is_finished() {
                break;
            }
            if let Some(item) = pending.take() {
                match frame_tx.try_send(item) {
                    Ok(()) => {}
                    Err(TrySendError::Full(item)) => pending = Some(item),
                    Err(TrySendError::Disconnected(_)) => break,
                }
            }
            if saw_initial && pending.is_none() && produced < frame_count {
                let at = Instant::now();
                // The queued key and source both use the original scene frame number.
                let source_frame = range
                    .start
                    .checked_add(produced)
                    .ok_or(MediaError::Overflow)?;
                let rendered = source.frame(scene, source_frame);
                source_time += at.elapsed();
                match rendered {
                    Ok(frame) => {
                        pending = Some(ProducedFrame {
                            index: source_frame,
                            frame,
                            stats: source.source_stats(),
                        });
                        produced += 1;
                        peak_in_flight = peak_in_flight.max(produced.saturating_sub(last_encoded));
                    }
                    Err(error) => {
                        caller_error = Some(error);
                        abort.store(true, Ordering::Release);
                        break;
                    }
                }
                continue;
            }
            match progress_rx.recv_timeout(POLL) {
                Ok(event) => {
                    last_encoded = event.frames_encoded;
                    progress(event);
                    saw_initial = true;
                    if cancel.load(Ordering::Acquire) {
                        abort.store(true, Ordering::Release);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        // Release a blocked progress sender before join when the caller failed.
        // A normal exit means the worker finished or disconnected its channel.
        let progress_rx = caller_error.is_none().then_some(progress_rx);
        drop(frame_tx);
        let worker_result = worker
            .join()
            .map_err(|_| MediaError::Encoder("pipeline worker panicked".into()))?;
        if let Some(error) = caller_error {
            return Err(error);
        }
        // A finished worker can leave a bounded number of callback events to drain.
        for event in progress_rx.into_iter().flatten() {
            check_cancel(cancel)?;
            progress(event);
        }
        check_cancel(cancel)?;
        // Only this thread can publish; cancellation never reports failure after publication.
        let mut stats = worker_result?.publish(output, cancel)?;
        stats.max_in_flight_frames = stats.max_in_flight_frames.max(peak_in_flight);
        stats.render_seconds = source_time.as_secs_f64();
        stats.elapsed_seconds = started.elapsed().as_secs_f64();
        Ok(stats)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    struct Source {
        calls: Rc<Cell<u64>>,
        failure: Option<u64>,
    }

    impl FrameSource for Source {
        fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
            self.calls.set(self.calls.get() + 1);
            if self.failure == Some(index) {
                return Err(MediaError::Render("injected source failure".into()));
            }
            // Distinct deterministic frames test actual encoder input ordering.
            let mut rgba = vec![index as u8; scene.width as usize * scene.height as usize * 4];
            for pixel in rgba.chunks_exact_mut(4) {
                pixel[3] = 255;
            }
            Ok(Frame {
                width: scene.width,
                height: scene.height,
                rgba,
            })
        }
        fn source_stats(&self) -> FrameSourceStats {
            FrameSourceStats {
                frames_requested: self.calls.get(),
                ..FrameSourceStats::default()
            }
        }
    }

    fn setup() -> (PathBuf, Scene, ExportOptions) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "pipeline-{}-{}",
                std::process::id(),
                TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
        // Own the leaf exclusively before tests remove it; never reuse a stale directory.
        fs::create_dir_all(folder.parent().unwrap()).unwrap();
        fs::create_dir(&folder).unwrap();
        let scene = Scene {
            authoring: None,
            authoring_instances: vec![],
            schema_version: 1,
            name: "pipeline test".into(),
            width: 32,
            height: 32,
            fps: FrameRate::new(60_000, 1001).unwrap(),
            duration_frames: 10,
            seed: 0,
            background: [0.0; 4],
            fonts: vec![],
            // Legacy scene fixtures inherit the default font scope.
            font_scope: None,
            assets: vec![],
            audio: None,
            camera: None,
            rig: None,
            output: None,
            compositions: vec![],
            layers: vec![],
        };
        (
            folder,
            scene,
            ExportOptions {
                threads: 1,
                fragment_frames: 3,
                ..ExportOptions::default()
            },
        )
    }

    fn source(failure: Option<u64>) -> Source {
        Source {
            calls: Rc::new(Cell::new(0)),
            failure,
        }
    }

    #[test]
    fn worker_can_queue_progress_while_caller_is_rendering() {
        // A timeout turns an accidental synchronous handshake into a test failure.
        let (tx, rx) = mpsc::sync_channel(2);
        let (done, ready) = mpsc::channel();
        let abort = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                for frames_encoded in 1..=2 {
                    forward_progress(
                        &tx,
                        &abort,
                        ExportProgress {
                            frames_encoded,
                            total_frames: 2,
                            source: FrameSourceStats::default(),
                        },
                    );
                }
                done.send(()).unwrap();
            });
            let result = ready.recv_timeout(Duration::from_secs(5));
            abort.store(true, Ordering::Release);
            result.unwrap();
            assert_eq!(rx.try_recv().unwrap().frames_encoded, 1);
            assert_eq!(rx.try_recv().unwrap().frames_encoded, 2);
        });
    }

    #[test]
    fn pipeline_matches_serial_bytes_and_keeps_callbacks_on_caller() {
        let (folder, scene, options) = setup();
        let cancel = AtomicBool::new(false);
        let serial = folder.join("serial.mp4");
        let parallel = folder.join("parallel.mp4");
        export_mp4_with_source(
            &scene,
            &mut source(None),
            &serial,
            &options,
            &cancel,
            |_| {},
        )
        .unwrap();
        let thread_id = thread::current().id();
        let mut events = Vec::new();
        let stats = export_mp4_with_source_pipelined(
            &scene,
            &mut source(None),
            &parallel,
            &options,
            &cancel,
            |event| {
                assert_eq!(thread::current().id(), thread_id);
                events.push(event.frames_encoded);
            },
        )
        .unwrap();
        assert_eq!(fs::read(serial).unwrap(), fs::read(parallel).unwrap());
        assert_eq!(events, (0..=scene.duration_frames).collect::<Vec<_>>());
        assert_eq!(stats.source.frames_requested, scene.duration_frames);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn slow_fragment_writes_bound_queue_and_cancel_without_publication() {
        const CHILD: &str = "RVE_PIPELINE_SLOW_SINK_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // Isolate test-only counters and bound a potential pipeline deadlock.
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "pipeline::tests::slow_fragment_writes_bound_queue_and_cancel_without_publication",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    assert!(status.success(), "slow-sink child failed: {status}");
                    return;
                }
                if Instant::now() >= deadline {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("slow-sink child did not exit within 30 seconds");
                }
                thread::sleep(Duration::from_millis(10));
            }
        }

        struct CountedSource {
            inner: Source,
            peak: u64,
        }
        impl FrameSource for CountedSource {
            fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
                let frame = self.inner.frame(scene, index)?;
                let received = TEST_QUEUE_RECEIVES.load(Ordering::SeqCst);
                self.peak = self
                    .peak
                    .max(self.inner.calls.get().saturating_sub(received));
                Ok(frame)
            }
            fn source_stats(&self) -> FrameSourceStats {
                self.inner.source_stats()
            }
        }

        let (folder, mut scene, mut options) = setup();
        scene.duration_frames = 24;
        options.fragment_frames = 1;
        let serial = folder.join("serial.mp4");
        let delayed = folder.join("delayed.mp4");
        let cancel = AtomicBool::new(false);
        export_mp4_with_source(
            &scene,
            &mut source(None),
            &serial,
            &options,
            &cancel,
            |_| {},
        )
        .unwrap();
        TEST_QUEUE_RECEIVES.store(0, Ordering::SeqCst);
        TEST_FRAGMENT_WRITES.store(0, Ordering::SeqCst);
        TEST_FRAGMENT_DELAY_MS.store(20, Ordering::SeqCst);
        let mut counted = CountedSource {
            inner: source(None),
            peak: 0,
        };
        export_mp4_with_source_pipelined(&scene, &mut counted, &delayed, &options, &cancel, |_| {})
            .unwrap();
        assert!(TEST_FRAGMENT_WRITES.load(Ordering::SeqCst) >= 2);
        // One queued frame and one pending frame are allowed. A receive and its
        // test counter can briefly straddle this observation, hence the third.
        assert!(
            (1..=3).contains(&counted.peak),
            "queue peak {}",
            counted.peak
        );
        assert_eq!(fs::read(&serial).unwrap(), fs::read(&delayed).unwrap());

        TEST_FRAGMENT_WRITES.store(0, Ordering::SeqCst);
        TEST_FRAGMENT_DELAY_MS.store(200, Ordering::SeqCst);
        TEST_FRAGMENT_RELEASE.store(false, Ordering::SeqCst);
        TEST_FRAGMENT_WAIT_FOR_RELEASE.store(true, Ordering::SeqCst);
        let cancelled_output = folder.join("cancelled.mp4");
        let cancelled = AtomicBool::new(false);
        let result = thread::scope(|scope| {
            scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(15);
                while TEST_FRAGMENT_WRITES.load(Ordering::Acquire) == 0 && Instant::now() < deadline
                {
                    thread::sleep(Duration::from_millis(1));
                }
                // Cancellation is raised while the controlled sink write is stalled.
                cancelled.store(true, Ordering::Release);
                TEST_FRAGMENT_RELEASE.store(true, Ordering::Release);
            });
            export_mp4_with_source_pipelined(
                &scene,
                &mut source(None),
                &cancelled_output,
                &options,
                &cancelled,
                |_| {},
            )
        });
        TEST_FRAGMENT_DELAY_MS.store(0, Ordering::SeqCst);
        TEST_FRAGMENT_WAIT_FOR_RELEASE.store(false, Ordering::SeqCst);
        assert!(TEST_FRAGMENT_WRITES.load(Ordering::SeqCst) > 0);
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert!(!cancelled_output.exists());
        // Temporary fragments are removed; only the two successful exports remain.
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn completed_worker_output_is_unpublished_until_caller_checks_cancel() {
        let (folder, scene, options) = setup();
        let cancel = AtomicBool::new(false);
        let output = folder.join("deferred.mp4");
        // This deterministic handoff reproduces cancellation after encoding completed.
        let prepared = export_mp4_with_source_internal(
            &scene,
            &mut source(None),
            &output,
            &options,
            &cancel,
            |_| {},
        )
        .unwrap();
        assert!(!output.exists());
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            prepared.publish(&output, &cancel),
            Err(MediaError::Cancelled)
        ));
        assert!(!output.exists());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn cancellation_failure_and_callback_panic_never_publish_or_leave_partials() {
        let (folder, scene, options) = setup();
        let existing = folder.join("existing.mp4");
        fs::write(&existing, b"existing").unwrap();
        let mut existing_source = source(None);
        assert!(
            export_mp4_with_source_pipelined(
                &scene,
                &mut existing_source,
                &existing,
                &options,
                &AtomicBool::new(false),
                |_| {},
            )
            .is_err()
        );
        assert_eq!(existing_source.calls.get(), 0);
        assert_eq!(fs::read(&existing).unwrap(), b"existing");
        fs::remove_file(existing).unwrap();
        // Cover every callback boundary including initial, fragment and final events.
        for at in 0..=scene.duration_frames {
            let cancel = AtomicBool::new(false);
            let mut src = source(None);
            let mut events = Vec::new();
            let result = export_mp4_with_source_pipelined(
                &scene,
                &mut src,
                &folder.join(format!("cancel-{at}.mp4")),
                &options,
                &cancel,
                |event| {
                    events.push(event.frames_encoded);
                    if event.frames_encoded == at {
                        cancel.store(true, Ordering::Release);
                    }
                },
            );
            assert!(matches!(result, Err(MediaError::Cancelled)));
            assert!(events.into_iter().eq(0..=at));
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
            if at == 0 {
                assert_eq!(src.calls.get(), 0);
            }
        }
        // A producer failure must close both channels even with queued progress.
        for at in 0..scene.duration_frames {
            let mut src = source(Some(at));
            let result = export_mp4_with_source_pipelined(
                &scene,
                &mut src,
                &folder.join("failure.mp4"),
                &options,
                &AtomicBool::new(false),
                |_| {},
            );
            assert!(matches!(result, Err(MediaError::Render(_))));
            assert_eq!(src.calls.get(), at + 1);
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = export_mp4_with_source_pipelined(
                &scene,
                &mut source(None),
                &folder.join("panic.mp4"),
                &options,
                &AtomicBool::new(false),
                |event| {
                    if event.frames_encoded == scene.duration_frames {
                        panic!("injected callback panic");
                    }
                },
            );
        }));
        assert!(result.is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn midflight_source_and_progress_panics_release_worker() {
        const CHILD: &str = "RVE_PIPELINE_UNWIND_CHILD";
        let child_root = std::env::var_os(CHILD);
        if child_root.is_none() {
            struct OwnedMarker(PathBuf);
            impl Drop for OwnedMarker {
                fn drop(&mut self) {
                    let _ = fs::remove_file(self.0.join("completed"));
                    let _ = fs::remove_dir(&self.0);
                }
            }
            // An exclusive directory makes the child completion witness unambiguous.
            let root =
                std::env::temp_dir().join(format!("rve-pipeline-unwind-{}", std::process::id()));
            fs::create_dir(&root).unwrap();
            let marker = OwnedMarker(root);
            // Run potential deadlocks in an owned child with a bounded wait.
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "pipeline::tests::midflight_source_and_progress_panics_release_worker",
                    "--nocapture",
                ])
                .env(CHILD, &marker.0)
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    assert!(status.success(), "pipeline panic child failed: {status}");
                    assert_eq!(
                        fs::read(marker.0.join("completed")).unwrap(),
                        b"source-and-progress"
                    );
                    return;
                }
                if Instant::now() >= deadline {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("pipeline panic child did not exit within 30 seconds");
                }
                thread::sleep(Duration::from_millis(10));
            }
        }

        struct PanicSource {
            calls: Rc<Cell<u64>>,
        }
        impl FrameSource for PanicSource {
            fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
                self.calls.set(self.calls.get() + 1);
                if index == 2 {
                    panic!("injected source panic");
                }
                source(None).frame(scene, index)
            }
        }

        let (folder, scene, options) = setup();
        let calls = Rc::new(Cell::new(0));
        let mut panic_source = PanicSource {
            calls: calls.clone(),
        };
        let source_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = export_mp4_with_source_pipelined(
                &scene,
                &mut panic_source,
                &folder.join("source-panic.mp4"),
                &options,
                &AtomicBool::new(false),
                |_| {},
            );
        }));
        assert!(source_result.is_err());
        assert_eq!(calls.get(), 3);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

        let mut saw_three = false;
        let progress_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = export_mp4_with_source_pipelined(
                &scene,
                &mut source(None),
                &folder.join("progress-panic.mp4"),
                &options,
                &AtomicBool::new(false),
                |event| {
                    if event.frames_encoded == 3 {
                        saw_three = true;
                        panic!("injected midflight progress panic");
                    }
                },
            );
        }));
        assert!(progress_result.is_err() && saw_three);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        fs::remove_dir_all(folder).unwrap();
        // Only a child that completed both panic checks can leave this witness.
        let marker = PathBuf::from(child_root.unwrap()).join("completed");
        fs::write(marker, b"source-and-progress").unwrap();
    }
}
