//! CLI access to bounded overlapping spectral-flux window suggestions.
use crate::transients::RoundingChoice;
use rve_audio::{
    AudioError, AudioFormat, AudioLimits, AudioSource, SPECTRAL_ONSET_VERSION, SampleClock,
    SpectralOnsetConfig, SpectralOnsetDetector, TransientEvent,
};
use rve_project::Project;
use serde_json::{Value, json};
use std::{
    error::Error,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) struct Options {
    pub fft_size: usize,
    pub threshold: f64,
    pub refractory_samples: u64,
    pub peak_radius_samples: Option<u64>,
    pub max_samples: u64,
    pub max_events: usize,
    pub rounding: RoundingChoice,
    pub event_names: Vec<String>,
    pub event_use_peaks: bool,
    pub tempo_grid: bool,
    pub tempo_use_peaks: bool,
    pub tempo_positions: Option<usize>,
    pub tempo_candidate: Option<usize>,
    pub tempo_local_windows: Option<usize>,
    pub tempo_local_start_index: Option<usize>,
}

pub(crate) fn run(scene: &Path, options: Options) -> Result<Value, Box<dyn Error>> {
    validate_event_names(&options.event_names, options.max_events)?;
    if !(1..=100_000_000).contains(&options.max_samples) {
        return Err("max-samples must be in 1..=100000000".into());
    }
    if options
        .tempo_positions
        .is_some_and(|n| !(1..=4096).contains(&n))
        || options.tempo_candidate.is_some_and(|n| n >= 8)
    {
        return Err("tempo positions must be 1..=4096 and candidate must be 0..7".into());
    }
    if options
        .tempo_local_windows
        .is_some_and(|n| !(1..=64).contains(&n))
        || options.tempo_local_start_index.is_some_and(|n| n > 16_384)
    {
        return Err("tempo local windows must be 1..=64 and start index at most 16384".into());
    }
    let limits = AudioLimits::default();
    let config = SpectralOnsetConfig {
        fft_size: options.fft_size,
        threshold: options.threshold,
        refractory_samples: options.refractory_samples,
        max_frames: options.max_samples,
        max_events: options.max_events,
    };
    // Validate controls and worst-case work before opening captured project inputs.
    SpectralOnsetDetector::new(
        AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        },
        0,
        config,
        &limits,
    )?;
    let cancel = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&cancel);
    ctrlc::set_handler(move || signal.store(true, Ordering::Release))?;
    let mut cancelled = || cancel.load(Ordering::Acquire);
    let project = Project::open_with_limits_and_kernels_cancellable(
        scene,
        &rve_scene::ResourceLimits::default(),
        rve_render::kernels::TrustedKernelRegistry::builtin(),
        &mut cancelled,
    )?;
    if project.scene.audio.is_none() {
        return Err("scene has no root audio timeline".into());
    }
    let mut source = project
        .audio_inputs
        .timeline_source_cancellable(&project.scene, &mut cancelled)?;
    let total = source.total_samples();
    let format = source.format();
    let mut detector = SpectralOnsetDetector::new(format, 0, config, &limits)?;
    let stop = total.min(config.max_frames);
    while detector.next_sample() < stop {
        if cancelled() {
            return Err(AudioError::Cancelled.into());
        }
        let count = (stop - detector.next_sample()).min(4096) as usize;
        let block = source
            .read_block_cancellable(count, &mut cancelled)?
            .ok_or_else(|| {
                AudioError::Invalid("audio source ended before declared timeline".into())
            })?;
        if block.frames() == 0
            || block.frames() > count
            || block.format != format
            || block.start_sample != detector.next_sample()
        {
            return Err(AudioError::Invalid(
                "analysis source returned discontinuous or oversized PCM".into(),
            )
            .into());
        }
        detector.push_cancellable(&block, &mut cancelled)?;
    }
    if cancelled() {
        return Err(AudioError::Cancelled.into());
    }
    detector.finish()?;
    if cancelled() {
        return Err(AudioError::Cancelled.into());
    }
    let clock = SampleClock::new(format.sample_rate)?;
    let events = detector.events().iter().map(|event| {
        let suggestion = TransientEvent { sample: event.sample, peak: 0.0 }.suggest_frame(clock, project.scene.fps, options.rounding.into())?;
        Ok::<_, AudioError>(json!({"sample": event.sample, "strength": event.strength,
            "frame":suggestion.frame,"within_scene":suggestion.frame < project.scene.duration_frames,
            "frame_minus_sample":{"negative":suggestion.error_negative,"numerator":suggestion.error_numerator.to_string(),"denominator":suggestion.error_denominator}}))
    }).collect::<Result<Vec<_>, _>>()?;
    // Keep SIGINT observable until the complete bounded result is ready to return.
    if cancelled() {
        return Err(AudioError::Cancelled.into());
    }
    let mut result = json!({"analysis_version":SPECTRAL_ONSET_VERSION,"method":"overlapping_channel_max_spectral_flux",
        "scope":"root mixed channels; suggested window centers are not sample-exact onsets, beats or lyric alignment",
        "content_hash":project.content_hash,"sample_rate":format.sample_rate,"channels":format.channels,
        "total_samples":total,"analyzed_samples":detector.next_sample(),"complete":detector.next_sample()==total,
        "fft_size":config.fft_size,"hop_samples":config.fft_size/2,"threshold":config.threshold,
        "refractory_samples":config.refractory_samples,"rounding":match options.rounding { RoundingChoice::Floor => "floor", RoundingChoice::Nearest => "nearest" },"total_events":detector.total_events(),
        "truncated":detector.truncated(),"events":events});
    let peaks = options
        .peak_radius_samples
        .map(|radius| rve_audio::spectral_onset::spectral_local_peaks(detector.events(), radius))
        .transpose()?;
    if let (Some(radius), Some(peaks)) = (options.peak_radius_samples, peaks.as_ref()) {
        let projected = peaks.iter().map(|event| {
            let frame = TransientEvent { sample: event.sample, peak: 0.0 }
                .suggest_frame(clock, project.scene.fps, options.rounding.into())?;
            Ok::<_, AudioError>(json!({"sample":event.sample,"strength":event.strength,
                "frame":frame.frame,"within_scene":frame.frame < project.scene.duration_frames,
                "frame_minus_sample":{"negative":frame.error_negative,"numerator":frame.error_numerator.to_string(),"denominator":frame.error_denominator}}))
        }).collect::<Result<Vec<_>, _>>()?;
        // Selection only sees stored threshold crossings; omitted windows can change peaks.
        result["spectral_peaks"] = json!({"version":1,"radius_samples":radius,
            "input_truncated":detector.truncated(),"analysis_complete":detector.next_sample()==total,
            "refractory_filtered":config.refractory_samples != 0,
            "scope":"local maxima among stored threshold crossings; approximate window centers, not beats",
            "events":projected});
    }
    if !options.event_names.is_empty() {
        // Recipe events use the root clock only; nested owner-local clocks need explicit conversion.
        let source = if options.event_use_peaks {
            &result["spectral_peaks"]["events"]
        } else {
            &result["events"]
        };
        result["recipe_events"] = bind_events(&options.event_names, source)?;
        if options.event_use_peaks {
            result["recipe_event_source"] = json!("spectral_local_peaks");
        }
        result["recipe_event_clock"] = json!({"kind": "root_frames", "fps": project.scene.fps,
            "duration_frames": project.scene.duration_frames});
    }
    if options.tempo_grid {
        // Candidate work is bounded independently of the detector's output cap.
        // Peak selection is explicit; the historical all-crossings path is unchanged.
        let selected = if options.tempo_use_peaks {
            peaks
                .as_deref()
                .ok_or("tempo peak input requires --peak-radius-samples")?
        } else {
            detector.events()
        };
        let onsets: Vec<u64> = selected.iter().take(64).map(|event| event.sample).collect();
        let hypotheses = rve_audio::tempo_grid::tempo_grid_hypotheses_cancellable(
            format.sample_rate,
            &onsets,
            &mut cancelled,
        )?;
        let positions = if let Some(limit) = options.tempo_positions {
            let rank = options.tempo_candidate.unwrap_or(0);
            let candidate = hypotheses
                .get(rank)
                .ok_or("requested tempo candidate is unavailable")?;
            let start = *onsets.first().ok_or("tempo grid has no onset span")?;
            let end = onsets
                .last()
                .ok_or("tempo grid has no onset span")?
                .checked_add(1)
                .ok_or(AudioError::Overflow)?;
            let grid = rve_audio::tempo_grid::tempo_grid_positions(
                candidate.anchor_sample,
                candidate.interval_samples,
                start,
                end,
                limit,
            )?;
            let projected = grid.samples.iter().map(|&sample| {
                let frame = TransientEvent { sample, peak: 0.0 }.suggest_frame(clock, project.scene.fps, options.rounding.into())?;
                Ok::<_, AudioError>(json!({"sample":sample,"frame":frame.frame,
                    "within_scene":frame.frame < project.scene.duration_frames,
                    "frame_minus_sample":{"negative":frame.error_negative,"numerator":frame.error_numerator.to_string(),"denominator":frame.error_denominator}}))
            }).collect::<Result<Vec<_>, _>>()?;
            // Multiple sample positions may map to the same coarse video frame.
            let frame_collisions = projected
                .windows(2)
                .any(|pair| pair[0]["frame"] == pair[1]["frame"]);
            Some(
                json!({"version":1,"candidate_index":rank,"start_sample":start,"end_sample_exclusive":end,
                "total_positions":grid.total_positions,"truncated":grid.truncated,
                "frame_collisions":frame_collisions,
                "scope":"periodic predictions within the stored onset prefix, not verified beat events or downbeats",
                "positions":projected}),
            )
        } else {
            None
        };
        result["tempo_grid"] = json!({"version":1,"source":"spectral_window_centers",
            "used_onsets":onsets.len(),"total_onsets":detector.total_events(),
            "prefix_truncated":detector.total_events() > onsets.len() as u64,
            "analysis_complete":detector.next_sample()==total,
            "tolerance_samples":format.sample_rate / 50,
            "scope":"competing periodic hypotheses, not beat certainty or lyric timing",
            "hypotheses":hypotheses});
        if options.tempo_use_peaks {
            result["tempo_grid"]["source"] = json!("spectral_local_peaks");
            result["tempo_grid"]["available_selected_onsets"] = json!(selected.len());
            result["tempo_grid"]["prefix_truncated"] =
                json!(detector.truncated() || selected.len() > onsets.len());
        }
        if let Some(limit) = options.tempo_local_windows {
            // Page through the selected onset prefix; windows never certify beats or a unique tempo.
            let samples: Vec<u64> = selected.iter().map(|event| event.sample).collect();
            let page = rve_audio::tempo_grid::local_tempo_windows_cancellable(
                format.sample_rate,
                &samples,
                options.tempo_local_start_index.unwrap_or(0),
                limit,
                &mut cancelled,
            )?;
            result["tempo_local_windows"] = json!({"version":1,"source":"spectral_local_peaks",
                "window_onsets":32,"step_onsets":16,"available_selected_onsets":samples.len(),
                "input_truncated":detector.truncated(),"analysis_complete":detector.next_sample()==total,
                "scope":"local competing periodic hypotheses; rankings are not calibrated tempo or beat certainty",
                "next_onset_index":page.next_onset_index,"windows":page.windows});
        }
        if let Some(positions) = positions {
            result["tempo_grid_positions"] = positions;
        }
    }
    if cancelled() {
        return Err(AudioError::Cancelled.into());
    }
    Ok(result)
}

fn validate_event_names(names: &[String], max_events: usize) -> Result<(), Box<dyn Error>> {
    if names.len() > 64 || names.len() > max_events {
        return Err("event-name count must be at most 64 and max-events".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for name in names {
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            || !seen.insert(name)
        {
            return Err("event-name must be unique and contain 1..128 ASCII letters, digits, underscores or hyphens".into());
        }
    }
    Ok(())
}

fn bind_events(names: &[String], events: &Value) -> Result<Value, Box<dyn Error>> {
    let events = events.as_array().ok_or("invalid internal event list")?;
    if events.len() < names.len() {
        return Err("not enough spectral suggestions for requested event names".into());
    }
    let mut result = serde_json::Map::new();
    let mut previous = None;
    for (name, event) in names.iter().zip(events) {
        let frame = event["frame"]
            .as_u64()
            .ok_or("invalid internal event frame")?;
        if event["within_scene"] != true {
            return Err("a selected suggestion rounds outside the scene".into());
        }
        if previous.is_some_and(|old| frame <= old) {
            return Err("selected suggestions collide on the frame clock".into());
        }
        previous = Some(frame);
        result.insert(name.clone(), frame.into());
    }
    Ok(result.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_rejects_collisions_missing_and_outside_frames() {
        let names = vec!["first".to_owned(), "second".to_owned()];
        // Distinct samples can quantize to one frame and cannot form an ordered cue pair.
        let collision =
            json!([{"frame": 3, "within_scene": true}, {"frame": 3, "within_scene": true}]);
        assert!(bind_events(&names, &collision).is_err());
        assert!(bind_events(&names, &json!([{"frame": 1, "within_scene": true}])).is_err());
        assert!(
            bind_events(
                &names,
                &json!([{"frame": 1, "within_scene": true}, {"frame": 2, "within_scene": false}])
            )
            .is_err()
        );
        assert!(validate_event_names(&names, 1).is_err());
    }
}
