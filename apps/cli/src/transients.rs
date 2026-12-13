//! Independent CLI access to bounded root-mix threshold crossing suggestions.

use clap::ValueEnum;
use rve_audio::{
    AudioError, AudioFormat, AudioLimits, AudioSource, Rounding, SampleClock,
    TRANSIENT_ANALYSIS_VERSION, TransientConfig, TransientDetector,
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

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum RoundingChoice {
    Floor,
    Nearest,
}

impl From<RoundingChoice> for Rounding {
    fn from(value: RoundingChoice) -> Self {
        match value {
            RoundingChoice::Floor => Self::Floor,
            RoundingChoice::Nearest => Self::Nearest,
        }
    }
}

pub(crate) struct Options {
    pub threshold: f32,
    pub release_threshold: f32,
    pub refractory_samples: u64,
    pub max_samples: u64,
    pub max_events: usize,
    pub rounding: RoundingChoice,
}

pub(crate) fn run(scene: &Path, options: Options) -> Result<Value, Box<dyn Error>> {
    if !(1..=100_000_000).contains(&options.max_samples) {
        return Err("transient analysis requires max-samples in 1..=100000000".into());
    }
    let limits = AudioLimits::default();
    let config = TransientConfig {
        threshold: options.threshold,
        release_threshold: options.release_threshold,
        refractory_samples: options.refractory_samples,
        max_frames: options.max_samples,
        max_events: options.max_events,
    };
    // Reject invalid controls before capturing potentially large inputs.
    TransientDetector::new(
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
    let detector = analyze(&mut source, total, config, &mut cancelled)?;
    if cancelled() {
        return Err(AudioError::Cancelled.into());
    }
    let clock = SampleClock::new(format.sample_rate)?;
    let events = detector
        .events()
        .iter()
        .map(|event| {
            let frame = event.suggest_frame(clock, project.scene.fps, options.rounding.into())?;
            // Decimal text preserves the full u128 error value in JSON clients.
            Ok::<_, AudioError>(
                json!({"sample":event.sample,"peak":event.peak,"frame":frame.frame,
            "within_scene":frame.frame < project.scene.duration_frames,
            "frame_minus_sample":{"negative":frame.error_negative,
            "numerator":frame.error_numerator.to_string(),"denominator":frame.error_denominator}}),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    if cancelled() {
        return Err(AudioError::Cancelled.into());
    }
    Ok(
        json!({"analysis_version":TRANSIENT_ANALYSIS_VERSION,"content_hash":project.content_hash,
        "scope":"root mixed audio after track channel maps; threshold crossings are not beats or lyric alignment",
        "sample_rate":format.sample_rate,"channels":format.channels,"total_samples":total,
        "analyzed_samples":detector.next_sample(),"complete":detector.next_sample()==total,
        "threshold":options.threshold,"release_threshold":options.release_threshold,
        "refractory_samples":options.refractory_samples,"rounding":match options.rounding {RoundingChoice::Floor => "floor", RoundingChoice::Nearest => "nearest"},
        "total_events":detector.total_events(),"truncated":detector.truncated(),"events":events}),
    )
}

fn analyze<S: AudioSource>(
    source: &mut S,
    total: u64,
    config: TransientConfig,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<TransientDetector, AudioError> {
    let format = source.format();
    let mut detector = TransientDetector::new(format, 0, config, &AudioLimits::default())?;
    let stop = total.min(config.max_frames);
    while detector.next_sample() < stop {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        let requested = (stop - detector.next_sample()).min(4096) as usize;
        let block = source
            .read_block_cancellable(requested, cancelled)?
            .ok_or_else(|| {
                AudioError::Invalid("audio source ended before declared timeline".into())
            })?;
        // Do not admit a source that skips time, changes format, spins or exceeds the requested prefix.
        if block.format != format
            || block.start_sample != detector.next_sample()
            || block.frames() == 0
            || block.frames() > requested
        {
            return Err(AudioError::Invalid(
                "analysis source returned discontinuous or oversized PCM".into(),
            ));
        }
        detector.push_cancellable(&block, cancelled)?;
    }
    if cancelled() {
        return Err(AudioError::Cancelled);
    }
    Ok(detector)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_audio::PcmBlock;
    struct Source {
        position: u64,
        short: bool,
    }
    impl AudioSource for Source {
        fn format(&self) -> AudioFormat {
            AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            }
        }
        fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, AudioError> {
            if self.short {
                return Ok(None);
            }
            let start = self.position;
            self.position += max as u64;
            Ok(Some(PcmBlock::new(
                start,
                self.format(),
                vec![0.0; max],
                &AudioLimits::default(),
            )?))
        }
    }
    #[test]
    fn cancellation_and_truncated_source_never_return_partial_results() {
        let cfg = TransientConfig {
            threshold: 0.5,
            release_threshold: 0.1,
            refractory_samples: 1,
            max_frames: 20,
            max_events: 1,
        };
        let mut calls = 0;
        let result = analyze(
            &mut Source {
                position: 0,
                short: false,
            },
            20,
            cfg,
            &mut || {
                calls += 1;
                calls >= 5
            },
        );
        assert!(matches!(result, Err(AudioError::Cancelled)));
        assert!(
            analyze(
                &mut Source {
                    position: 0,
                    short: true
                },
                20,
                cfg,
                &mut || false
            )
            .is_err()
        );
    }

    #[test]
    fn discontinuous_or_oversized_source_never_returns_partial_results() {
        struct BadSource {
            discontinuous: bool,
        }
        impl AudioSource for BadSource {
            fn format(&self) -> AudioFormat {
                AudioFormat {
                    sample_rate: 48_000,
                    channels: 1,
                }
            }
            fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, AudioError> {
                // Either skip a sample or exceed the requested frame budget.
                let start = u64::from(self.discontinuous);
                let size = max + usize::from(!self.discontinuous);
                Ok(Some(PcmBlock::new(
                    start,
                    self.format(),
                    vec![0.0; size],
                    &AudioLimits::default(),
                )?))
            }
        }
        let config = TransientConfig {
            threshold: 0.5,
            release_threshold: 0.1,
            refractory_samples: 1,
            max_frames: 20,
            max_events: 1,
        };
        for discontinuous in [true, false] {
            let result = analyze(&mut BadSource { discontinuous }, 20, config, &mut || false);
            assert!(matches!(result, Err(AudioError::Invalid(_))));
        }
    }
}
