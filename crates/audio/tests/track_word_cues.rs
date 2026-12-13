use rve_audio::{
    AudioFormat, AudioSource, ChannelMap, TimelineAsset, TimelineLimits, TimelinePlan,
    TimelineSource, TimelineTrack, WordCue,
};
use std::{collections::BTreeMap, io::Cursor, sync::Arc};

fn cue(text: &str, start_sample: u64, end_sample: u64) -> WordCue {
    WordCue {
        text: text.into(),
        start_sample,
        end_sample,
    }
}

fn source(
    rate: u32,
    output_rate: u32,
    length: usize,
    track: TimelineTrack,
    limits: &TimelineLimits,
) -> TimelineSource {
    let mut bytes = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(
        &mut bytes,
        hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .unwrap();
    // Sample-coded PCM permits an independent trim/loop/offset oracle at equal rates.
    for index in 0..length {
        writer.write_sample((index + 1) as f32 / 100.0).unwrap();
    }
    writer.finalize().unwrap();
    let bytes: Arc<[u8]> = bytes.into_inner().into();
    let asset = TimelineAsset::new(move || Ok(Box::new(Cursor::new(bytes.clone()))));
    TimelineSource::new(
        TimelinePlan {
            format: AudioFormat {
                sample_rate: output_rate,
                channels: 1,
            },
            total_samples: track.end_sample + 3,
            tracks: vec![track],
        },
        BTreeMap::from([("voice".into(), asset)]),
        limits,
    )
    .unwrap()
}

fn track(start: u64, end: u64, trim_start: u64, trim_end: u64, looped: bool) -> TimelineTrack {
    TimelineTrack {
        id: "speech".into(),
        asset: "voice".into(),
        start_sample: start,
        end_sample: end,
        source_start_sample: trim_start,
        source_end_sample: Some(trim_end),
        playback_rate: rve_core::FrameRate {
            numerator: 1,
            denominator: 1,
        },
        transition: None,
        gain: 1.0,
        channel_map: ChannelMap {
            weights: vec![vec![1.0]],
        },
        fade_in_samples: 0,
        fade_out_samples: 0,
        looped,
    }
}

#[test]
fn admitted_track_projects_trim_loop_partial_tail_and_absolute_offset() {
    let mut audio = source(
        48_000,
        48_000,
        10,
        track(3, 14, 2, 6, true),
        &Default::default(),
    );
    let mapped = audio
        .map_word_cues("speech", &[cue("cut", 1, 4), cue("tail", 4, 8)])
        .unwrap();
    assert_eq!(
        mapped,
        vec![
            cue("cut", 3, 5),
            cue("tail", 5, 7),
            cue("cut", 7, 9),
            cue("tail", 9, 11),
            cue("cut", 11, 13),
            cue("tail", 13, 14)
        ]
    );
    let mut pcm = Vec::new();
    while let Some(block) = audio.read_block(3).unwrap() {
        pcm.extend(block.samples);
    }
    let expected: Vec<_> = (0..17)
        .map(|sample| {
            if (3..14).contains(&sample) {
                ((sample - 3) % 4 + 3) as f32 / 100.0
            } else {
                0.0
            }
        })
        .collect();
    assert_eq!(pcm, expected);
    // Metadata projection is independent of sequential audio consumption.
    assert_eq!(
        audio
            .map_word_cues("speech", &[cue("cut", 1, 4), cue("tail", 4, 8)])
            .unwrap(),
        mapped
    );
}

#[test]
fn resampled_loop_uses_one_continuous_clock_instead_of_rounding_each_period() {
    let audio = source(
        44_100,
        48_000,
        400,
        track(17, 1017, 13, 150, true),
        &Default::default(),
    );
    let mapped = audio
        .map_word_cues("speech", &[cue("a", 10, 72), cue("b", 72, 160)])
        .unwrap();
    // Independent timestamp-membership oracle: output n belongs to [a,b) iff
    // a*48000 <= n*44100 < b*48000. No production rounding helper is reused.
    let mut expected = Vec::new();
    for period in 0..7u64 {
        for (text, lo, hi) in [("a", 0, 59), ("b", 59, 137)] {
            let positions: Vec<_> = (0..1000u64)
                .filter(|n| {
                    n * 44_100 >= (period * 137 + lo) * 48_000
                        && n * 44_100 < (period * 137 + hi) * 48_000
                })
                .collect();
            if let (Some(first), Some(last)) = (positions.first(), positions.last()) {
                expected.push(cue(text, 17 + first, 18 + last));
            }
        }
    }
    assert_eq!(mapped, expected);
}

#[test]
fn playback_rate_projects_trim_loop_and_finite_silence_on_one_clock() {
    let mut looping = track(17, 1017, 13, 150, true);
    looping.playback_rate = rve_core::FrameRate::new(3, 2).unwrap();
    let audio = source(44_100, 48_000, 400, looping, &Default::default());
    let mapped = audio
        .map_word_cues("speech", &[cue("a", 10, 72), cue("b", 72, 160)])
        .unwrap();
    let mut expected = Vec::new();
    // Check source-membership directly at each output sample, without production rounding helpers.
    for period in 0..12u64 {
        for (text, lo, hi) in [("a", 0, 59), ("b", 59, 137)] {
            let positions: Vec<_> = (0..1000u64)
                .filter(|n| {
                    n * 44_100 * 3 >= (period * 137 + lo) * 48_000 * 2
                        && n * 44_100 * 3 < (period * 137 + hi) * 48_000 * 2
                })
                .collect();
            if let (Some(first), Some(last)) = (positions.first(), positions.last()) {
                expected.push(cue(text, 17 + first, 18 + last));
            }
        }
    }
    assert_eq!(mapped, expected);
    let mut finite = track(4, 40, 0, 13, false);
    finite.playback_rate = rve_core::FrameRate::new(2, 1).unwrap();
    let mut audio = source(48_000, 44_100, 20, finite, &Default::default());
    // 13 * 44100 / (48000 * 2) rounds to six output samples.
    assert_eq!(
        audio
            .map_word_cues("speech", &[cue("voice", 0, 20)])
            .unwrap(),
        vec![cue("voice", 4, 10)]
    );
    while let Some(block) = audio.read_block(8).unwrap() {
        for (index, sample) in block.samples.iter().enumerate() {
            if block.start_sample + index as u64 >= 10 {
                assert_eq!(*sample, 0.0);
            }
        }
    }
}

#[test]
fn finite_source_clips_to_nearest_resampler_length_before_silence_padding() {
    let mut audio = source(
        48_000,
        44_100,
        20,
        track(4, 40, 0, 13, false),
        &Default::default(),
    );
    // 13*44100/48000 = 11.94375: ceil and nearest both twelve here.
    assert_eq!(
        audio
            .map_word_cues("speech", &[cue("voice", 0, 20)])
            .unwrap(),
        vec![cue("voice", 4, 16)]
    );
    while let Some(block) = audio.read_block(8).unwrap() {
        for (index, value) in block.samples.iter().enumerate() {
            if block.start_sample + index as u64 >= 16 {
                assert_eq!(*value, 0.0);
            }
        }
    }
    // 7*44100/48000 = 6.43125: ceil would incorrectly extend into padding.
    let audio = source(
        48_000,
        44_100,
        20,
        track(4, 40, 0, 7, false),
        &Default::default(),
    );
    assert_eq!(
        audio
            .map_word_cues("speech", &[cue("voice", 0, 20)])
            .unwrap(),
        vec![cue("voice", 4, 10)]
    );
}

#[test]
fn downsampling_omits_collapsed_words_without_shifting_later_words() {
    let audio = source(
        48_000,
        8_000,
        12,
        track(5, 20, 0, 12, false),
        &Default::default(),
    );
    // The first sub-sample interval collapses under the documented ceiling
    // policy; the next word keeps its own boundary rather than being shifted.
    assert_eq!(
        audio
            .map_word_cues("speech", &[cue("tiny", 1, 2), cue("rest", 2, 12)])
            .unwrap(),
        vec![cue("rest", 6, 7)]
    );
}

#[test]
fn bounded_projection_rejects_huge_loops_and_invalid_metadata() {
    let mut limits = TimelineLimits::default();
    limits.audio.max_cues = 3;
    let audio = source(48_000, 48_000, 10, track(0, 1000, 0, 2, true), &limits);
    assert!(audio.map_word_cues("speech", &[cue("a", 0, 1)]).is_err());
    assert!(audio.map_word_cues("missing", &[]).is_err());
    assert!(audio.map_word_cues("speech", &[cue("bad", 0, 11)]).is_err());
    assert!(
        audio
            .map_word_cues("speech", &[cue("outside", 5, 7)])
            .unwrap()
            .is_empty()
    );
    limits.audio.max_cue_text_bytes = 5;
    let audio = source(48_000, 48_000, 10, track(0, 6, 0, 2, true), &limits);
    assert!(audio.map_word_cues("speech", &[cue("ş", 0, 1)]).is_err());
}
