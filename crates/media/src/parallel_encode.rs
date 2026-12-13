//! Bounded multi-context closed-GOP AV1 encoding into one fragmented MP4.

use super::*;
use std::collections::BTreeMap;
use std::sync::{
    Mutex,
    mpsc::{self, TrySendError},
};
use std::thread;

struct GopJob {
    chunk_index: usize,
    frames: Vec<Frame>,
}

struct EncodedPacket {
    data: Vec<u8>,
    is_key: bool,
}

struct EncodedGop {
    chunk_index: usize,
    sequence_header: Vec<u8>,
    packets: Vec<EncodedPacket>,
    pixel_conversion: Duration,
    encoder: Duration,
}

pub(super) fn build_rav1e_config(
    scene: &Scene,
    fps: FrameRate,
    options: &ExportOptions,
    tuning: &ExportTuning,
) -> Config {
    let mut settings = EncoderConfig::with_speed_preset(options.speed);
    settings.width = scene.width as usize;
    settings.height = scene.height as usize;
    settings.time_base = Rational {
        num: u64::from(fps.denominator),
        den: u64::from(fps.numerator),
    };
    settings.bit_depth = 8;
    settings.chroma_sampling = ChromaSampling::Cs420;
    settings.chroma_sample_position = ChromaSamplePosition::Unknown;
    settings.pixel_range = PixelRange::Limited;
    settings.color_description = Some(ColorDescription {
        color_primaries: ColorPrimaries::BT709,
        transfer_characteristics: TransferCharacteristics::BT709,
        matrix_coefficients: MatrixCoefficients::BT709,
    });
    settings.low_latency = true;
    settings.speed_settings.rdo_lookahead_frames = 1;
    settings.quantizer = options.quantizer;
    settings.tiles = tuning.requested_tiles();
    Config::new()
        .with_encoder_config(settings)
        .with_threads(options.threads)
}

fn encode_closed_gop(
    job: GopJob,
    scene: &Scene,
    fps: FrameRate,
    options: &ExportOptions,
    tuning: &ExportTuning,
    cancel: &AtomicBool,
    abort: &AtomicBool,
) -> Result<EncodedGop, MediaError> {
    let expected = job.frames.len() as u64;
    let mut pixel_conversion = Duration::ZERO;
    let mut encoder_time = Duration::ZERO;

    let enc_start = Instant::now();
    let config = build_rav1e_config(scene, fps, options, tuning);
    let mut encoder: Context<u8> = config
        .new_context()
        .map_err(|error| MediaError::Encoder(error.to_string()))?;
    encoder_time += enc_start.elapsed();

    let conv_start = Instant::now();
    let converter = ColorConverter::new();
    pixel_conversion += conv_start.elapsed();

    let mut packets = Vec::with_capacity(job.frames.len());
    let mut sequence_header: Option<Vec<u8>> = None;
    let mut submitted = 0_usize;
    let mut received = 0_u64;
    let mut eof_sent = false;

    loop {
        if cancel.load(Ordering::Acquire) || abort.load(Ordering::Acquire) {
            return Err(MediaError::Cancelled);
        }
        let enc_start = Instant::now();
        let packet = encoder.receive_packet();
        encoder_time += enc_start.elapsed();
        match packet {
            Ok(packet) => {
                if packet.input_frameno != received || received >= expected {
                    return Err(MediaError::Encoder(
                        "unexpected presentation/decode packet order in parallel GOP".into(),
                    ));
                }
                if packet.data.is_empty() || packet.data.len() > MAX_FRAGMENT_BYTES {
                    return Err(MediaError::Container(
                        "encoded packets must be nonempty and fit the 64 MiB payload budget".into(),
                    ));
                }
                if received == 0 {
                    let sequence = ObuIter::new(&packet.data)
                        .find(|(info, _)| info.obu_type == obu_type::SEQUENCE_HEADER)
                        .map(|(_, bytes)| bytes.to_vec())
                        .ok_or_else(|| {
                            MediaError::Container(
                                "first keyframe has no AV1 sequence header".into(),
                            )
                        })?;
                    if extract_av1_config(&sequence).is_none()
                        || packet.frame_type != FrameType::KEY
                    {
                        return Err(MediaError::Container(
                            "first packet has invalid AV1 configuration or is not a keyframe"
                                .into(),
                        ));
                    }
                    sequence_header = Some(sequence);
                }
                packets.push(EncodedPacket {
                    data: packet.data,
                    is_key: packet.frame_type == FrameType::KEY,
                });
                received += 1;
            }
            Err(EncoderStatus::NeedMoreData) if submitted < job.frames.len() => {
                let rendered = &job.frames[submitted];
                let conv_start = Instant::now();
                let mut frame = encoder.new_frame();
                converter.convert_encoder(rendered, &mut frame, cancel)?;
                pixel_conversion += conv_start.elapsed();
                let enc_start = Instant::now();
                encoder
                    .send_frame(frame)
                    .map_err(|error| MediaError::Encoder(error.to_string()))?;
                encoder_time += enc_start.elapsed();
                submitted += 1;
            }
            Err(EncoderStatus::NeedMoreData) if !eof_sent => {
                let enc_start = Instant::now();
                encoder
                    .send_frame(None)
                    .map_err(|error| MediaError::Encoder(error.to_string()))?;
                encoder_time += enc_start.elapsed();
                eof_sent = true;
            }
            Err(EncoderStatus::NeedMoreData | EncoderStatus::Encoded) => {}
            Err(EncoderStatus::LimitReached) => break,
            Err(other) => {
                return Err(MediaError::Encoder(format!(
                    "rav1e parallel GOP worker failed: {other:?}"
                )));
            }
        }
    }

    if received != expected {
        return Err(MediaError::Encoder(format!(
            "parallel GOP encoded {received} of {expected} frames"
        )));
    }
    let sequence_header = sequence_header
        .ok_or_else(|| MediaError::Container("parallel GOP produced no sequence header".into()))?;
    Ok(EncodedGop {
        chunk_index: job.chunk_index,
        sequence_header,
        packets,
        pixel_conversion,
        encoder: encoder_time,
    })
}

/// Encode closed-GOP fragments across `workers` parallel rav1e contexts while muxing in exact order.
#[allow(clippy::too_many_arguments)]
pub(super) fn export_mp4_parallel_gop<S: FrameSource + ?Sized>(
    scene: &Scene,
    source: &mut S,
    output: &Path,
    options: &ExportOptions,
    tuning: &ExportTuning,
    pcm: Option<&PcmAudio>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(ExportProgress),
    workers: usize,
) -> Result<PendingExport, MediaError> {
    let started = Instant::now();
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
    let gop_frames = u64::try_from(options.fragment_frames.clamp(1, MAX_FRAGMENT_SAMPLES))
        .map_err(|_| MediaError::Overflow)?;
    let total_chunks =
        usize::try_from(frame_count.div_ceil(gop_frames)).map_err(|_| MediaError::Overflow)?;
    let worker_count = workers.min(total_chunks).max(1);

    let mut timings = StageTimings::default();
    let mux_started = Instant::now();
    let mut staged = StagedOutput::new(output)?;
    timings.mux += mux_started.elapsed();

    progress(ExportProgress {
        frames_encoded: 0,
        total_frames: frame_count,
        source: source.source_stats(),
    });

    let abort = AtomicBool::new(false);
    let (job_tx, job_rx) = mpsc::sync_channel::<GopJob>(worker_count);
    let shared_rx = Mutex::new(job_rx);
    let (res_tx, res_rx) = mpsc::channel::<Result<EncodedGop, MediaError>>();

    let mut sequence_header: Option<Vec<u8>> = None;
    let mut muxer: Option<FragmentedMuxer> = None;
    let mut fragments = 0_u64;
    let mut buffered_frames = 0_usize;
    let mut buffered_bytes = 0_usize;
    let mut peak_fragment_bytes = 0_usize;
    let mut peak_fragment_samples = 0_usize;
    let mut encoded = 0_u64;
    let mut audio_written = 0_u64;
    let mut ready: BTreeMap<usize, EncodedGop> = BTreeMap::new();
    let mut next_chunk = 0_usize;
    let mut submitted_frames = 0_u64;
    let mut peak_in_flight = 0_u64;

    let expected_rgba = u64::from(scene.width)
        .checked_mul(u64::from(scene.height))
        .and_then(|pixels| pixels.checked_mul(4));

    let mux_result: Result<(), MediaError> = thread::scope(|scope| {
        for _ in 0..worker_count {
            let shared_rx = &shared_rx;
            let res_tx = res_tx.clone();
            let abort = &abort;
            scope.spawn(move || {
                loop {
                    if cancel.load(Ordering::Acquire) || abort.load(Ordering::Acquire) {
                        break;
                    }
                    let job = {
                        let guard = match shared_rx.lock() {
                            Ok(guard) => guard,
                            Err(_) => break,
                        };
                        guard.recv()
                    };
                    let Ok(job) = job else { break };
                    let outcome =
                        encode_closed_gop(job, scene, fps, options, tuning, cancel, abort);
                    let failed = outcome.is_err();
                    if res_tx.send(outcome).is_err() || failed {
                        abort.store(true, Ordering::Release);
                        break;
                    }
                }
            });
        }
        drop(res_tx);

        let mut drain_ready = |ready: &mut BTreeMap<usize, EncodedGop>,
                               next_chunk: &mut usize,
                               encoded: &mut u64,
                               audio_written: &mut u64,
                               buffered_frames: &mut usize,
                               buffered_bytes: &mut usize,
                               fragments: &mut u64,
                               sequence_header: &mut Option<Vec<u8>>,
                               muxer: &mut Option<FragmentedMuxer>,
                               timings: &mut StageTimings,
                               source_stats: FrameSourceStats|
         -> Result<(), MediaError> {
            while let Some(gop) = ready.remove(next_chunk) {
                timings.pixel_conversion += gop.pixel_conversion;
                timings.encoder += gop.encoder;
                let mux_started = Instant::now();
                if let Some(previous) = sequence_header.as_ref() {
                    if previous != &gop.sequence_header {
                        return Err(MediaError::Container(
                            "AV1 configuration changed between parallel GOP contexts".into(),
                        ));
                    }
                } else {
                    let sequence = gop.sequence_header.clone();
                    let mut fragment_config =
                        FragmentConfig::new(scene.width, scene.height, fps.numerator);
                    fragment_config.av1_sequence_header = Some(sequence.clone());
                    let mut writer = if let Some(pcm) = pcm {
                        FragmentedMuxer::new_with_audio(
                            fragment_config,
                            FragmentAudioConfig {
                                codec: AudioCodec::PcmS16Le,
                                sample_rate: pcm.sample_rate,
                                channels: pcm.channels,
                            },
                        )
                        .map_err(|error| MediaError::Container(error.to_string()))?
                    } else {
                        FragmentedMuxer::new(fragment_config)
                            .map_err(|error| MediaError::Container(error.to_string()))?
                    };
                    writer.set_cfr_sample_duration(
                        NonZeroU32::new(fps.denominator).ok_or(MediaError::Overflow)?,
                    );
                    staged.file.write_all(&writer.init_segment())?;
                    *sequence_header = Some(sequence);
                    *muxer = Some(writer);
                }
                let writer = muxer
                    .as_mut()
                    .ok_or_else(|| MediaError::Container("missing fragment writer".into()))?;
                for packet in gop.packets {
                    if buffered_bytes
                        .checked_add(packet.data.len())
                        .ok_or(MediaError::Overflow)?
                        > MAX_FRAGMENT_BYTES
                    {
                        flush_fragment(writer, &mut staged.file, fragments)?;
                        *buffered_bytes = 0;
                        *buffered_frames = 0;
                    }
                    let ticks = encoded
                        .checked_mul(u64::from(fps.denominator))
                        .ok_or(MediaError::Overflow)?;
                    writer
                        .write_video(ticks, ticks, &packet.data, packet.is_key)
                        .map_err(|error| MediaError::Container(error.to_string()))?;
                    if let Some(pcm) = pcm {
                        let next_frame = encoded.checked_add(1).ok_or(MediaError::Overflow)?;
                        let target = pcm_samples_for_frames(next_frame, fps, pcm.sample_rate)?;
                        write_pcm_until(writer, pcm, target, audio_written)?;
                    }
                    *buffered_frames =
                        buffered_frames.checked_add(1).ok_or(MediaError::Overflow)?;
                    *buffered_bytes = buffered_bytes
                        .checked_add(packet.data.len())
                        .ok_or(MediaError::Overflow)?;
                    peak_fragment_bytes = peak_fragment_bytes.max(*buffered_bytes);
                    peak_fragment_samples = peak_fragment_samples.max(*buffered_frames);
                    *encoded = encoded.checked_add(1).ok_or(MediaError::Overflow)?;
                    if *buffered_frames >= options.fragment_frames.min(MAX_FRAGMENT_SAMPLES) {
                        flush_fragment(writer, &mut staged.file, fragments)?;
                        *buffered_bytes = 0;
                        *buffered_frames = 0;
                    }
                }
                timings.mux += mux_started.elapsed();
                *next_chunk += 1;
                progress(ExportProgress {
                    frames_encoded: *encoded,
                    total_frames: frame_count,
                    source: source_stats,
                });
            }
            Ok(())
        };

        let mut tx = Some(job_tx);
        for chunk_index in 0..total_chunks {
            check_cancel(cancel)?;
            let chunk_start = (chunk_index as u64) * gop_frames;
            let chunk_len = (frame_count - chunk_start).min(gop_frames) as usize;
            let mut frames = Vec::with_capacity(chunk_len);
            let render_started = Instant::now();
            for offset in 0..chunk_len {
                check_cancel(cancel)?;
                let source_frame = range
                    .start
                    .checked_add(chunk_start + offset as u64)
                    .ok_or(MediaError::Overflow)?;
                let rendered = source.frame(scene, source_frame)?;
                if rendered.width != scene.width
                    || rendered.height != scene.height
                    || expected_rgba != Some(rendered.rgba.len() as u64)
                {
                    abort.store(true, Ordering::Release);
                    return Err(MediaError::Render(
                        "frame source returned incompatible dimensions or payload length".into(),
                    ));
                }
                frames.push(rendered);
            }
            timings.render += render_started.elapsed();
            submitted_frames += chunk_len as u64;
            peak_in_flight = peak_in_flight.max(submitted_frames.saturating_sub(encoded));

            let mut pending_job = Some(GopJob {
                chunk_index,
                frames,
            });
            while let Some(job) = pending_job.take() {
                // Always drain completed chunks while submitting so the bounded queue never deadlocks.
                while let Ok(item) = res_rx.try_recv() {
                    let gop = item?;
                    ready.insert(gop.chunk_index, gop);
                }
                drain_ready(
                    &mut ready,
                    &mut next_chunk,
                    &mut encoded,
                    &mut audio_written,
                    &mut buffered_frames,
                    &mut buffered_bytes,
                    &mut fragments,
                    &mut sequence_header,
                    &mut muxer,
                    &mut timings,
                    source.source_stats(),
                )?;
                check_cancel(cancel)?;
                match tx.as_ref().expect("sender alive").try_send(job) {
                    Ok(()) => break,
                    Err(TrySendError::Full(returned)) => {
                        pending_job = Some(returned);
                        match res_rx.recv_timeout(Duration::from_millis(2)) {
                            Ok(item) => {
                                let gop = item?;
                                ready.insert(gop.chunk_index, gop);
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                return Err(MediaError::Cancelled);
                            }
                        }
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        abort.store(true, Ordering::Release);
                        // Prefer any worker error already queued before reporting generic disconnect.
                        if let Ok(Err(err)) = res_rx.try_recv() {
                            return Err(err);
                        }
                        return Err(MediaError::Cancelled);
                    }
                }
            }
        }

        // Close job queue so workers exit after finishing remaining GOPs.
        tx.take();
        while next_chunk < total_chunks {
            check_cancel(cancel)?;
            match res_rx.recv_timeout(Duration::from_millis(5)) {
                Ok(item) => {
                    let gop = item?;
                    ready.insert(gop.chunk_index, gop);
                    drain_ready(
                        &mut ready,
                        &mut next_chunk,
                        &mut encoded,
                        &mut audio_written,
                        &mut buffered_frames,
                        &mut buffered_bytes,
                        &mut fragments,
                        &mut sequence_header,
                        &mut muxer,
                        &mut timings,
                        source.source_stats(),
                    )?;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(MediaError::Encoder(
                        "parallel GOP encoder stopped before completing all chunks".into(),
                    ));
                }
            }
        }
        Ok(())
    });

    if let Err(err) = mux_result {
        abort.store(true, Ordering::Release);
        return Err(err);
    }

    let mux_started = Instant::now();
    let writer = muxer
        .as_mut()
        .ok_or_else(|| MediaError::Container("no frames were encoded".into()))?;
    if let Some(pcm) = pcm {
        let total_samples = pcm.frame_count();
        write_pcm_until(writer, pcm, total_samples, &mut audio_written)?;
    }
    if buffered_frames > 0 {
        flush_fragment(writer, &mut staged.file, &mut fragments)?;
    }
    staged.file.flush()?;
    staged.file.sync_all()?;
    let bytes_written = staged.file.metadata()?.len();
    timings.mux += mux_started.elapsed();

    Ok(PendingExport {
        staged,
        started,
        stats: ExportStats {
            frames_submitted: submitted_frames,
            frames_encoded: encoded,
            fragments_written: fragments,
            bytes_written,
            max_buffered_fragment_samples: peak_fragment_samples,
            max_fragment_payload_bytes: peak_fragment_bytes,
            max_in_flight_frames: peak_in_flight,
            elapsed_seconds: started.elapsed().as_secs_f64(),
            render_seconds: timings.render.as_secs_f64(),
            pixel_conversion_seconds: timings.pixel_conversion.as_secs_f64(),
            encoder_seconds: timings.encoder.as_secs_f64(),
            mux_seconds: timings.mux.as_secs_f64(),
            source: source.source_stats(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_scene::FrameRate;

    struct TestRenderSource<'a>(&'a mut Renderer);

    impl FrameSource for TestRenderSource<'_> {
        fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
            self.0
                .render(scene, index)
                .map_err(|error| MediaError::Render(error.to_string()))
        }
    }

    #[test]
    fn parallel_gop_export_produces_valid_multi_fragment_mp4() {
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "name": "parallel-gop-test",
            "width": 64,
            "height": 64,
            "fps": {"numerator": 30, "denominator": 1},
            "duration_frames": 18,
            "background": [0.1, 0.2, 0.3, 1.0],
            "fonts": [],
            "layers": [{
                "id": "box",
                "content": {"type": "rect", "width": 20.0, "height": 20.0, "radius": 0.0},
                "color": [0.9, 0.4, 0.2, 1.0],
                "transform": {"x": 4.0, "y": 4.0},
                "animations": [{"property": "x", "keyframes": [
                    {"frame": 0, "value": 4.0},
                    {"frame": 17, "value": 36.0}
                ]}]
            }]
        }))
        .unwrap();
        let dir = std::env::temp_dir().join(format!("rve-parallel-gop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let output = dir.join("out.mp4");
        let mut renderer = Renderer::new(&scene, &dir).unwrap();
        let mut source = TestRenderSource(&mut renderer);
        let options = ExportOptions {
            speed: 10,
            quantizer: 120,
            threads: 1,
            fragment_frames: 6,
        };
        let tuning = ExportTuning::default().with_encode_workers(3).unwrap();
        let cancel = AtomicBool::new(false);
        let mut last_progress = 0;
        let stats = export_mp4_with_source_tuned(
            &scene,
            &mut source,
            &output,
            &options,
            &tuning,
            &cancel,
            |event| last_progress = event.frames_encoded,
        )
        .unwrap();
        assert_eq!(stats.frames_submitted, 18);
        assert_eq!(stats.frames_encoded, 18);
        assert_eq!(stats.fragments_written, 3);
        assert_eq!(last_progress, 18);
        assert!(stats.bytes_written > 200);
        let _ = fs::remove_dir_all(&dir);
        let _ = FrameRate::new(30, 1);
    }

    #[test]
    fn parallel_gop_export_with_pcm_audio_interleaves_samples() {
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "name": "parallel-gop-pcm-test",
            "width": 64,
            "height": 64,
            "fps": {"numerator": 30, "denominator": 1},
            "duration_frames": 12,
            "background": [0.1, 0.2, 0.3, 1.0],
            "fonts": [],
            "layers": []
        }))
        .unwrap();
        let dir = std::env::temp_dir().join(format!("rve-parallel-gop-pcm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let output = dir.join("out-pcm.mp4");
        let mut renderer = Renderer::new(&scene, &dir).unwrap();
        let mut source = TestRenderSource(&mut renderer);
        let options = ExportOptions {
            speed: 10,
            quantizer: 120,
            threads: 1,
            fragment_frames: 6,
        };
        let tuning = ExportTuning::default().with_encode_workers(2).unwrap();
        let sample_rate = 48_000_u32;
        let channels = 2_u16;
        // 12 frames at 30 fps = 0.4 s = 19_200 stereo frames.
        let samples = vec![0_i16; 19_200 * usize::from(channels)];
        let pcm = PcmAudio {
            sample_rate,
            channels,
            samples,
        };
        let cancel = AtomicBool::new(false);
        let stats = export_mp4_with_source_and_pcm(
            &scene,
            &mut source,
            &pcm,
            &output,
            &options,
            &tuning,
            &cancel,
            |_| {},
        )
        .unwrap();
        assert_eq!(stats.frames_submitted, 12);
        assert_eq!(stats.frames_encoded, 12);
        assert_eq!(stats.fragments_written, 2);
        assert!(stats.bytes_written > 19_200 * 4);
        let _ = fs::remove_dir_all(&dir);
    }
}
