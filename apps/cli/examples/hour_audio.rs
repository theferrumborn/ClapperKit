//! Development-only long-form WAV benchmark using real v3 snapshots, DSP and independent decoding.
// Generated scenes and their receipts use the current scene schema.
use clap::Parser;
use rve_audio::{
    AudioFormat, AudioLimits, AudioSource, PcmBlock, SymphoniaSource, WavSink, export_wav,
    pcm16_wav_data_bytes,
};
use rve_project::Project;
use rve_scene::Scene;
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Parser)]
struct Args {
    #[arg(long)]
    output: PathBuf,
    #[arg(long, default_value_t = 3600)]
    seconds: u64,
    #[arg(long)]
    verify_only: bool,
}
fn rss_bytes() -> Result<u64, String> {
    // OS process inspection is development instrumentation, never part of production audio export.
    let output = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("ps failed to inspect the benchmark process".into());
    }
    let kib = String::from_utf8(output.stdout)
        .map_err(|error| error.to_string())?
        .trim()
        .parse::<u64>()
        .map_err(|error| error.to_string())?;
    kib.checked_mul(1024)
        .ok_or_else(|| "RSS byte conversion overflow".into())
}
struct RssSampler {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<Result<Value, String>>>,
}
impl RssSampler {
    fn start(path: &Path, phase: Arc<AtomicU8>) -> Result<Self, Box<dyn Error>> {
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let handle = thread::spawn(move || {
            let began = Instant::now();
            let mut writer = BufWriter::new(file);
            let mut count = [0u64; 4];
            let mut maximum = [0u64; 4];
            let mut failures = 0u64;
            while !done.load(Ordering::Acquire) {
                let stage = usize::from(phase.load(Ordering::Acquire).min(3));
                match rss_bytes() {
                    Ok(rss) => {
                        count[stage] += 1;
                        maximum[stage] = maximum[stage].max(rss);
                        writeln!(writer,"{}",json!({"elapsed_seconds":began.elapsed().as_secs_f64(),"phase":(["setup","export","decode","done"][stage]),"rss_bytes":rss})).map_err(|error|error.to_string())?;
                        writer.flush().map_err(|error| error.to_string())?;
                    }
                    Err(error) => {
                        failures += 1;
                        writeln!(
                            writer,
                            "{}",
                            json!({"elapsed_seconds":began.elapsed().as_secs_f64(),"error":error})
                        )
                        .map_err(|error| error.to_string())?;
                    }
                }
                thread::sleep(Duration::from_millis(500));
            }
            writer.flush().map_err(|error| error.to_string())?;
            Ok(
                json!({"interval_ms":500,"sample_counts_by_phase":count,"max_rss_bytes_by_phase":maximum,"max_rss_bytes":maximum.into_iter().max().unwrap_or(0),"sampling_errors":failures,"method":"ps -o rss= for benchmark PID; KiB converted to bytes; streaming JSONL"}),
            )
        });
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }
    fn finish(mut self) -> Result<Value, Box<dyn Error>> {
        self.stop.store(true, Ordering::Release);
        let result = self
            .handle
            .take()
            .ok_or("missing sampler thread")?
            .join()
            .map_err(|_| "RSS sampler panicked")??;
        Ok(result)
    }
}
impl Drop for RssSampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
struct Progress<S: AudioSource> {
    source: S,
    minute: u64,
    rate: u64,
    phase: &'static str,
}
impl<S: AudioSource> AudioSource for Progress<S> {
    fn format(&self) -> AudioFormat {
        self.source.format()
    }
    fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, rve_audio::AudioError> {
        let result = self.source.read_block(max)?;
        if let Some(block) = &result {
            let position = block.start_sample + block.frames() as u64;
            let minute = position / self.rate / 60;
            if minute > self.minute {
                self.minute = minute;
                eprintln!(
                    "{}",
                    json!({"phase":self.phase,"sample_frames":position,"timeline_seconds":position as f64/self.rate as f64})
                );
            }
        }
        Ok(result)
    }
}
fn create_project(directory: &Path, seconds: u64) -> Result<Scene, Box<dyn Error>> {
    if seconds == 0 {
        return Err("positive timeline seconds required".into());
    }
    let frames = seconds.checked_mul(60).ok_or("frame count overflow")?;
    let scene: Scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(
        &json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"Original triangle loop audio-hour study","width":64,"height":64,"fps":{"numerator":60,"denominator":1},"duration_frames":frames,"seed":20261030,"background":[0.02,0.02,0.02,1],"fonts":[],"layers":[],"audio":{"sample_rate":44100,"channels":2,"assets":[{"id":"triangle","path":"source.wav"}],"tracks":[{"id":"trim-loop-resample","asset":"triangle","start_frame":0,"end_frame":frames,"source_start_sample":6000,"source_end_sample":42000,"gain":0.8,"channel_map":[[1],[-0.5]],"fade_in_samples":4410,"fade_out_samples":4410,"loop":true}],"word_cues":[]}}),
    )?)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid benchmark scene: {errors:?}"))?;
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("source.wav"))?;
    let sync = file.try_clone()?;
    let limits = AudioLimits::default();
    let format = AudioFormat {
        sample_rate: 48_000,
        channels: 1,
    };
    let mut sink = WavSink::new(file, format, &limits)?;
    for start in (0..48000u64).step_by(4096) {
        let count = (48000 - start).min(4096);
        let samples = (start..start + count)
            .map(|sample| {
                let phase = (sample % 480) as i32;
                let code = (if phase < 240 {
                    phase - 120
                } else {
                    360 - phase
                }) * 64;
                code as f32 / 32768.0
            })
            .collect();
        sink.write_block(&PcmBlock::new(start, format, samples, &limits)?)?;
    }
    sink.finalize()?;
    sync.sync_all()?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("scene.json"))?;
    file.write_all(&serde_json::to_vec_pretty(&scene)?)?;
    file.sync_all()?;
    Ok(scene)
}
fn decode_hour(path: &Path, total: u64) -> Result<Value, Box<dyn Error>> {
    let mut decoder = SymphoniaSource::open(path, &AudioLimits::default())?;
    if decoder.format()
        != (AudioFormat {
            sample_rate: 44100,
            channels: 2,
        })
    {
        return Err("unexpected independently decoded WAV format".into());
    }
    let mut count = 0u64;
    let mut square = [0.0f64; 2];
    let mut peak = [0.0f32; 2];
    let mut first = None;
    let mut last = [0.0f32; 2];
    let mut previous: Option<[f32; 2]> = None;
    let mut template = [[0.0f32; 2]; 441];
    let mut template_count = 0usize;
    let mut first_fade = Vec::with_capacity(4410);
    let mut periodic_error = [0.0f32; 2];
    let mut fade_in_error = [0.0f32; 2];
    let mut fade_out_error = [0.0f32; 2];
    let mut matrix_error = 0.0f32;
    let mut seam_jump = [0.0f32; 2];
    let mut seam_count = 0u64;
    let mut clipped = 0u64;
    let mut minute = 0u64;
    while let Some(block) = decoder.read_block(4093)? {
        if block.start_sample != count {
            return Err("independent decode sample cursor mismatch".into());
        }
        for samples in block.samples.chunks_exact(2) {
            if count >= total {
                return Err("independent decoder produced excess samples".into());
            }
            let frame = [samples[0], samples[1]];
            first.get_or_insert(frame);
            last = frame;
            for channel in 0..2 {
                if !frame[channel].is_finite() {
                    return Err("nonfinite independent PCM".into());
                }
                square[channel] += f64::from(frame[channel]).powi(2);
                peak[channel] = peak[channel].max(frame[channel].abs());
                if frame[channel].abs() >= 32767.0 / 32768.0 {
                    clipped += 1;
                }
            }
            matrix_error = matrix_error.max((frame[1] + frame[0] * 0.5).abs());
            let phase = (count % 441) as usize;
            if count < 4410 {
                first_fade.push(frame);
            }
            if (4410..4851).contains(&count) {
                template[phase] = frame;
                template_count += 1;
            }
            if count >= 4851 && count < total - 4410 {
                for channel in 0..2 {
                    periodic_error[channel] = periodic_error[channel]
                        .max((frame[channel] - template[phase][channel]).abs());
                }
            }
            if count >= total - 4410 {
                let gain = (total - 1 - count) as f64 / 4410.0;
                for channel in 0..2 {
                    fade_out_error[channel] = fade_out_error[channel].max(
                        (f64::from(frame[channel]) - f64::from(template[phase][channel]) * gain)
                            .abs() as f32,
                    );
                }
            }
            if count > 0 && count.is_multiple_of(33075) {
                if let Some(before) = previous {
                    for channel in 0..2 {
                        seam_jump[channel] =
                            seam_jump[channel].max((frame[channel] - before[channel]).abs());
                    }
                }
                seam_count += 1;
            }
            previous = Some(frame);
            count += 1;
        }
        let current = count / 44100 / 60;
        if current > minute {
            minute = current;
            eprintln!(
                "{}",
                json!({"phase":"decode","sample_frames":count,"timeline_seconds":count as f64/44100.0})
            );
        }
    }
    if count != total || template_count != 441 {
        return Err("independent decode count/template coverage mismatch".into());
    }
    for (index, frame) in first_fade.iter().enumerate() {
        let gain = index as f64 / 4410.0;
        for channel in 0..2 {
            fade_in_error[channel] = fade_in_error[channel].max(
                (f64::from(frame[channel]) - f64::from(template[index % 441][channel]) * gain).abs()
                    as f32,
            );
        }
    }
    if first != Some([0.0, 0.0]) || last != [0.0, 0.0] || clipped != 0 {
        return Err("fade endpoints/clipping check failed".into());
    }
    if matrix_error > 2.0 / 32768.0
        || periodic_error
            .into_iter()
            .any(|error| error > 3.0 / 32768.0)
        || fade_out_error
            .into_iter()
            .any(|error| error > 3.0 / 32768.0)
        || fade_in_error.into_iter().any(|error| error > 0.001)
        || seam_jump.into_iter().any(|jump| jump > 0.003)
    {
        return Err(format!(
            "independent waveform consistency gate failed: matrix={matrix_error},period={periodic_error:?},fade_in={fade_in_error:?},fade_out={fade_out_error:?},seam={seam_jump:?}"
        ).into());
    }
    if seam_count != (total - 1) / 33075 {
        return Err("independent loop-seam count mismatch".into());
    }
    let rms = square.map(|value| (value / count as f64).sqrt());
    let ideal_rms = 0.1875 / (3.0f64).sqrt() * (1.0 - 4.0 * 4410.0 / (3.0 * total as f64)).sqrt();
    let mut triangle_error = 0.0f64;
    for (index, observed) in template.iter().enumerate() {
        // This independent continuous triangle reference fixes frequency, trim phase and gain.
        let phase = ((240 * 147 + index * 160) % (480 * 147)) as f64 / 147.0;
        let ideal = (if phase < 240.0 {
            phase - 120.0
        } else {
            360.0 - phase
        }) * 64.0
            / 32768.0
            * 0.8;
        triangle_error = triangle_error.max((f64::from(observed[0]) - ideal).abs());
    }
    if (rms[0] - ideal_rms).abs() > 0.002
        || (rms[1] - ideal_rms * 0.5).abs() > 0.001
        || !(0.18..0.2).contains(&peak[0])
        || triangle_error > 0.002
    {
        return Err(format!("independent amplitude/frequency/trim gate failed: rms={rms:?},ideal_rms={ideal_rms},peak={peak:?},triangle_error={triangle_error}").into());
    }
    Ok(
        json!({"decoder":"Symphonia0.6.1 PCM; full finalized WAV read","all_samples_decoded":true,"sample_frames_per_channel":count,"scalar_samples":count*2,"sample_rate":44100,"channels":2,"first_frame":first,"last_frame":last,"clipped_scalar_samples":clipped,"rms":rms,"ideal_rms_left_with_linear_fades":ideal_rms,"max_triangle_reference_error":triangle_error,"peak":peak,"matrix_max_abs_error":matrix_error,"steady_wave_period_frames":441,"period_template_frames_retained":441,"max_steady_period_error":periodic_error,"fade_in_window_frames_retained":first_fade.len(),"max_fade_in_error":fade_in_error,"max_fade_out_error":fade_out_error,"source_loop_output_period_frames":33075,"loop_seams_checked":seam_count,"max_loop_seam_step":seam_jump,"tolerances":{"matrix":2.0/32768.0,"steady_period":3.0/32768.0,"fade_out":3.0/32768.0,"fade_in_with_startup_transient":0.001,"loop_seam_step":0.003,"triangle_reference":0.002},"scope":"original 100Hz triangle fixture; finite FIR startup is included in fade-in tolerance; no general compressed codec claim"}),
    )
}
fn write_result(path: &Path, value: &Value) -> Result<(), Box<dyn Error>> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    Ok(())
}
fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    if !args.verify_only {
        fs::create_dir(&args.output)?;
    }
    let suffix = if args.verify_only {
        format!("verify-{}", std::process::id())
    } else {
        "run".into()
    };
    let phase = Arc::new(AtomicU8::new(0));
    let sampler = RssSampler::start(
        &args.output.join(format!("{suffix}.rss.jsonl")),
        phase.clone(),
    )?;
    let began = Instant::now();
    let scene = if args.verify_only {
        rve_scene::parse_scene_bytes(&fs::read(args.output.join("scene.json"))?)?
    } else {
        create_project(&args.output, args.seconds)?
    };
    let audio = scene
        .audio
        .as_ref()
        .ok_or("benchmark audio timeline missing")?;
    let total = audio.total_samples(scene.fps, scene.duration_frames)?;
    let format = AudioFormat {
        sample_rate: 44100,
        channels: 2,
    };
    let data_bytes = pcm16_wav_data_bytes(format, total, &AudioLimits::default())?;
    let wav = args.output.join("audio.wav");
    let cancel = Arc::new(AtomicBool::new(false));
    ctrlc::set_handler({
        let cancel = cancel.clone();
        move || cancel.store(true, Ordering::Release)
    })?;
    let setup_seconds = began.elapsed().as_secs_f64();
    let mut export_seconds = None;
    let mut export_stats = Value::Null;
    let mut snapshot = Value::Null;
    let export_start_rss = rss_bytes().ok();
    if !args.verify_only {
        let project = Project::open(&args.output.join("scene.json"))?;
        project.check_output(&wav)?;
        snapshot = json!({"project_hash":project.content_hash,"audio_hashes":project.audio_asset_hashes,"audio_snapshot_disk_bytes":project.audio_inputs.disk_bytes(),"audio_metadata_resident_bytes":project.audio_inputs.resident_bytes()});
        let source = project.audio_inputs.timeline_source(&project.scene)?;
        let mut source = Progress {
            source,
            minute: 0,
            rate: 44100,
            phase: "export",
        };
        phase.store(1, Ordering::Release);
        let clock = Instant::now();
        let stats = export_wav(&wav, &mut source, 16384, &cancel, &AudioLimits::default())?;
        export_seconds = Some(clock.elapsed().as_secs_f64());
        if stats.sample_frames != total
            || stats.data_bytes != data_bytes
            || stats.clipped_samples != 0
        {
            return Err("export sample/data/clipping mismatch".into());
        }
        export_stats = serde_json::to_value(stats)?;
    }
    let export_end_rss = rss_bytes().ok();
    phase.store(2, Ordering::Release);
    let clock = Instant::now();
    let decoded = decode_hour(&wav, total)?;
    let decode_seconds = clock.elapsed().as_secs_f64();
    let decode_end_rss = rss_bytes().ok();
    let actual_bytes = fs::metadata(&wav)?.len();
    if actual_bytes != data_bytes + 44 {
        return Err("actual PCM16 WAV file size mismatch".into());
    }
    phase.store(3, Ordering::Release);
    let rss = sampler.finish()?;
    let result = json!({"authorship":"original integer triangle; 1s PCM clip, 6000..42000source-sample trim, continuous loop then FFT resample","scene":args.output.join("scene.json"),"wav":wav,"fps":{"numerator":scene.fps.numerator,"denominator":scene.fps.denominator},"duration_frames":scene.duration_frames,"timeline_seconds":scene.duration_frames as f64/60.0,"timeline_is_one_hour":scene.duration_frames==216000,"source_sample_rate":48000,"source_sample_frames":48000,"trim_source_start":6000,"trim_source_end":42000,"output_sample_frames_per_channel":total,"output_pcm_bytes":data_bytes,"actual_wav_file_bytes":actual_bytes,"format":{"sample_rate":44100,"channels":2},"gain":0.8,"channel_matrix":[[1],[-0.5]],"fade_in_samples":4410,"fade_out_samples":4410,"export":export_stats,"independent_decode":decoded,"snapshot":snapshot,"setup_seconds":setup_seconds,"export_seconds":export_seconds,"decode_seconds":decode_seconds,"instrumented_elapsed_seconds":began.elapsed().as_secs_f64(),"periodic_rss":rss,"boundary_rss_bytes":{"export_start":export_start_rss,"export_end":export_end_rss,"decode_end":decode_end_rss},"memory_note":"bounded streaming PCM; verification retains 4410-frame fade window and 441-frame period, not whole film; ps is dev-only instrumentation","video_rendered":false,"audio_video_muxed":false,"audio_video_sync_proven":false});
    write_result(&args.output.join(format!("{suffix}.result.json")), &result)?;
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
