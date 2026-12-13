//! Small reproducible mixer benchmark; elapsed time excludes input creation.
use rve_audio::mix::{ChannelMap, Fade, MixInput, mix_block};
use rve_audio::{AudioFormat, AudioLimits, PcmBlock};
use std::{hint::black_box, time::Instant};

fn main() {
    let limits = AudioLimits::default();
    let format = AudioFormat {
        sample_rate: 48_000,
        channels: 2,
    };
    let count = 4096;
    let block = PcmBlock::new(
        0,
        format,
        (0..count * 2)
            .map(|i| ((i % 127) as f32 - 63.0) / 128.0)
            .collect(),
        &limits,
    )
    .unwrap();
    let map = ChannelMap {
        weights: vec![vec![1.0, 0.1], vec![-0.1, 0.9]],
    };
    let fade = Fade {
        start_sample: 0,
        end_sample: count as u64,
        fade_in_samples: 1024,
        fade_out_samples: 1024,
    };
    for tracks in [1, 4, 16] {
        let inputs: Vec<_> = (0..tracks)
            .map(|_| MixInput {
                block: &block,
                gain: 0.5,
                fade,
                channel_map: &map,
            })
            .collect();
        let start = Instant::now();
        let mut checksum = 0u64;
        for _ in 0..200 {
            // Consume every output bit to check that both implementations produce the same result.
            let mixed = mix_block(format, 0, count, black_box(&inputs), &limits).unwrap();
            for value in mixed.samples {
                checksum = checksum.wrapping_add(u64::from(value.to_bits()));
            }
        }
        println!(
            "tracks={tracks} seconds={:.6} checksum={checksum}",
            start.elapsed().as_secs_f64()
        );
    }
}
