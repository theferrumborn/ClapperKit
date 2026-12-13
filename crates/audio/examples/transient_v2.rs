//! Example: detect a stereo threshold crossing and map it to a fractional frame clock.

use rve_audio::{
    AudioFormat, AudioLimits, PcmBlock, Rounding, SampleClock, TransientConfig, TransientDetector,
};
use rve_core::FrameRate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let limits = AudioLimits::default();
    let format = AudioFormat {
        sample_rate: 48_000,
        channels: 2,
    };
    let mut detector = TransientDetector::new(
        format,
        0,
        TransientConfig {
            threshold: 0.5,
            release_threshold: 0.1,
            refractory_samples: 480,
            max_frames: 2_000,
            max_events: 16,
        },
        &limits,
    )?;
    let mut pcm = vec![0.0; 2 * 2_000];
    // Opposite-polarity channels cancel in a mono average while each channel remains nonzero.
    pcm[1602 * 2] = 0.8;
    pcm[1602 * 2 + 1] = -0.8;
    detector.push(&PcmBlock::new(0, format, pcm, &limits)?)?;
    for event in detector.events() {
        let mapped = event.suggest_frame(
            SampleClock::new(48_000)?,
            FrameRate::new(30_000, 1001)?,
            Rounding::Nearest,
        )?;
        println!(
            "sample={} frame={} error={}{} / {} samples",
            mapped.sample,
            mapped.frame,
            if mapped.error_negative { "-" } else { "+" },
            mapped.error_numerator,
            mapped.error_denominator
        );
    }
    Ok(())
}
