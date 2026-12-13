//! Structural probe for fragmented MP4 carrying raw PCM S16LE audio.
//! This does not yet mux video; it proves the muxide PCM sample entry path.
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use muxide::api::AudioCodec;
use muxide::fragmented::{FragmentAudioConfig, FragmentedMuxer};

#[test]
fn fragmented_pcm_audio_only_mp4_is_written() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pcm-probe.mp4");
    let mut muxer = FragmentedMuxer::new_audio_only(FragmentAudioConfig {
        codec: AudioCodec::PcmS16Le,
        sample_rate: 48_000,
        channels: 2,
    })
    .unwrap();
    let mut file = fs::File::create(&path).unwrap();
    file.write_all(&muxer.init_segment()).unwrap();
    let frames_per_chunk = 480_u64;
    let mut pts = 0_u64;
    for chunk in 0..50_u32 {
        let mut data = Vec::with_capacity((frames_per_chunk as usize) * 4);
        for frame in 0..frames_per_chunk {
            let sample = ((chunk as i64 * 480 + frame as i64) % 480) as i16 - 240;
            data.extend_from_slice(&sample.to_le_bytes());
            data.extend_from_slice(&sample.to_le_bytes());
        }
        muxer.write_audio(pts, pts, &data).unwrap();
        pts += frames_per_chunk;
        if muxer.ready_to_flush() {
            file.write_all(&muxer.flush_segment().unwrap()).unwrap();
        }
    }
    if let Some(segment) = muxer.flush_segment() {
        file.write_all(&segment).unwrap();
    }
    drop(file);
    let bytes = fs::read(&path).unwrap();
    assert!(
        bytes.len() > 1_000,
        "PCM fMP4 is too small: {}",
        bytes.len()
    );
    assert_eq!(&bytes[4..8], b"ftyp");
}
