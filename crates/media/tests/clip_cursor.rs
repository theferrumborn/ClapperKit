//! Incremental cursor evidence against the independently decoded retained fixture.
#![cfg(feature = "clip-decode")]

use std::path::PathBuf;
use std::sync::Arc;

use rve_media::clip_color::{ChromaSiting, ColorDescription, Matrix, Primaries, Range, Transfer};
use rve_media::clip_cursor::ClipFrameCursor;
use rve_media::clip_decode::{ClipDecodeError, ClipDecodeLimits};
use sha2::{Digest, Sha256};

fn evidence_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures")
        .join(relative)
}

fn fixture() -> (Arc<[u8]>, Vec<serde_json::Value>) {
    let bytes: Arc<[u8]> = Arc::from(
        std::fs::read(evidence_path(
            "skill-audio-current-v1/project-sync/video.mp4",
        ))
        .unwrap(),
    );
    let reference: Vec<serde_json::Value> = serde_json::from_slice(
        &std::fs::read(evidence_path(
            "clip-import-reference-v1/reference-sha256.json",
        ))
        .unwrap(),
    )
    .unwrap();
    (bytes, reference)
}

#[test]
fn cursor_decodes_all_frames_and_rewinds_without_retaining_the_clip() {
    let (bytes, reference) = fixture();
    let limits = ClipDecodeLimits {
        max_input_bytes: bytes.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let mut cursor = ClipFrameCursor::new(bytes.clone(), &limits).unwrap();
    let metadata = cursor.metadata();
    assert_eq!((metadata.width, metadata.height), (320, 180));
    assert_eq!(
        (metadata.time_base_num, metadata.time_base_den),
        (1, 30_000)
    );
    assert_eq!(metadata.sample_count, Some(150));
    assert_eq!(metadata.sample_duration, Some(1001));
    assert!(metadata.sample_durations_uniform);
    assert_eq!(
        (metadata.frame_rate_num, metadata.frame_rate_den),
        (Some(30_000), Some(1001))
    );
    for expected in &reference {
        let frame = cursor
            .next_frame(&mut || false)
            .unwrap()
            .expect("reference frame");
        assert_eq!(frame.pts, expected["pts"].as_i64());
        assert_eq!(
            frame.color,
            ColorDescription {
                primaries: Primaries::Bt709,
                transfer: Transfer::Bt709,
                matrix: Matrix::Bt709,
                range: Range::Limited,
                chroma_siting: ChromaSiting::Unspecified,
            }
        );
        let hashes = frame
            .planes
            .iter()
            .map(|plane| format!("{:x}", Sha256::digest(plane)))
            .collect::<Vec<_>>();
        assert_eq!(hashes, {
            expected["sha256_yuv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        });
    }
    assert!(cursor.next_frame(&mut || false).unwrap().is_none());
    cursor.rewind().unwrap();
    let first = cursor.next_frame(&mut || false).unwrap().unwrap();
    assert_eq!(first.pts, Some(0));
    assert_eq!(cursor.frames_read(), 1);
}

#[test]
fn cursor_enforces_frame_and_packet_budgets() {
    let (bytes, _) = fixture();
    let limits = ClipDecodeLimits {
        max_input_bytes: bytes.len() as u64,
        max_frames: 2,
        ..ClipDecodeLimits::default()
    };
    let mut cursor = ClipFrameCursor::new(bytes.clone(), &limits).unwrap();
    assert!(cursor.next_frame(&mut || false).unwrap().is_some());
    assert!(cursor.next_frame(&mut || false).unwrap().is_some());
    assert!(matches!(
        cursor.next_frame(&mut || false),
        Err(ClipDecodeError::Limit(
            "clip frame count exceeds max_frames"
        ))
    ));

    let tiny_packets = ClipDecodeLimits {
        max_input_bytes: bytes.len() as u64,
        max_packets: 2,
        ..ClipDecodeLimits::default()
    };
    // The bounded demuxer rejects the aggregate sample budget while opening,
    // before the cursor's own per-packet guard can fire.
    let error = match ClipFrameCursor::new(bytes, &tiny_packets) {
        Ok(_) => panic!("tiny packet budget must be rejected at open"),
        Err(error) => error,
    };
    assert!(
        matches!(&error, ClipDecodeError::Container(message) if message.contains("sample budget")),
        "unexpected packet-budget error: {error}"
    );
}

#[test]
fn cursor_seek_reaches_a_later_reference_frame_after_early_frames() {
    let (bytes, reference) = fixture();
    let limits = ClipDecodeLimits {
        max_input_bytes: bytes.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let mut cursor = ClipFrameCursor::new(bytes, &limits).unwrap();
    for _ in 0..10 {
        cursor.next_frame(&mut || false).unwrap().unwrap();
    }
    let target = &reference[120];
    let target_pts = target["pts"].as_i64().unwrap();
    let keyframe_pts = cursor.seek_to_pts(target_pts).unwrap();
    assert!(
        keyframe_pts <= target_pts,
        "seek must land at or before the target keyframe"
    );
    loop {
        let frame = cursor.next_frame(&mut || false).unwrap().unwrap();
        if frame.pts == Some(target_pts) {
            let hashes = frame
                .planes
                .iter()
                .map(|plane| format!("{:x}", Sha256::digest(plane)))
                .collect::<Vec<_>>();
            assert_eq!(hashes, {
                target["sha256_yuv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| value.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            });
            return;
        }
    }
}

#[test]
fn cursor_detects_an_embedded_audio_stream_without_decoding_it() {
    let bytes: Arc<[u8]> =
        Arc::from(std::fs::read(evidence_path("clip-audio-policy-v1/audio-track.mp4")).unwrap());
    let (_, reference) = fixture();
    let limits = ClipDecodeLimits {
        max_input_bytes: bytes.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let mut cursor = ClipFrameCursor::new(bytes, &limits).unwrap();
    let metadata = cursor.metadata();
    assert_eq!(metadata.audio_stream_count, 1);
    assert_eq!(metadata.non_video_stream_count, 1);
    let frame = cursor.next_frame(&mut || false).unwrap().unwrap();
    let hashes = frame
        .planes
        .iter()
        .map(|plane| format!("{:x}", Sha256::digest(plane)))
        .collect::<Vec<_>>();
    assert_eq!(hashes, {
        reference[0]["sha256_yuv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    });
}

#[test]
fn cursor_seeks_into_an_hour_long_clip_without_decoding_the_prefix() {
    let bytes: Arc<[u8]> = Arc::from(std::fs::read(evidence_path("hour64-long.mp4")).unwrap());
    let limits = ClipDecodeLimits {
        max_input_bytes: bytes.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let mut cursor = ClipFrameCursor::new(bytes, &limits).unwrap();
    let metadata = cursor.metadata();
    assert_eq!((metadata.width, metadata.height), (64, 64));
    assert_eq!((metadata.time_base_num, metadata.time_base_den), (1, 60));
    assert_eq!(metadata.sample_count, Some(216_000));
    assert_eq!(metadata.sample_duration, Some(1));
    let target_pts = 215_999;
    let keyframe_pts = cursor.seek_to_pts(target_pts).unwrap();
    assert!(keyframe_pts <= target_pts);
    loop {
        let frame = cursor.next_frame(&mut || false).unwrap().unwrap();
        if frame.pts == Some(target_pts) {
            assert!(frame.index < 216_000);
            assert_eq!(frame.planes.len(), 3);
            assert_eq!(frame.plane_dimensions, vec![(64, 64), (32, 32), (32, 32)]);
            return;
        }
    }
}

#[test]
fn cursor_reports_vfr_and_nonzero_start_contract_fixtures() {
    let vfr: Arc<[u8]> =
        Arc::from(std::fs::read(evidence_path("clip-contract-fixtures-v1/vfr.mp4")).unwrap());
    let limits = ClipDecodeLimits {
        max_input_bytes: vfr.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let cursor = ClipFrameCursor::new(vfr, &limits).unwrap();
    let metadata = cursor.metadata();
    assert!(!metadata.sample_durations_uniform);
    assert_eq!(metadata.sample_duration, None);
    assert_eq!(metadata.sample_count, Some(60));

    let offset: Arc<[u8]> =
        Arc::from(std::fs::read(evidence_path("clip-contract-fixtures-v1/offset.mp4")).unwrap());
    let limits = ClipDecodeLimits {
        max_input_bytes: offset.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let cursor = ClipFrameCursor::new(offset, &limits).unwrap();
    let metadata = cursor.metadata();
    assert_eq!(metadata.start_time, Some(3000));
    assert!(metadata.edit_list_entries > 0);
}

#[test]
fn cursor_probe_reports_hdr_fullrange_color_and_rewinds() {
    for (path, expected) in [
        (
            "clip-contract-fixtures-v1/hdr.mp4",
            ColorDescription {
                primaries: Primaries::Other(9),
                transfer: Transfer::Other(16),
                matrix: Matrix::Other(9),
                range: Range::Limited,
                chroma_siting: ChromaSiting::Unspecified,
            },
        ),
        (
            "clip-contract-fixtures-v1/fullrange.mp4",
            ColorDescription {
                primaries: Primaries::Bt709,
                transfer: Transfer::Bt709,
                matrix: Matrix::Bt709,
                range: Range::Full,
                chroma_siting: ChromaSiting::Unspecified,
            },
        ),
    ] {
        let bytes: Arc<[u8]> = Arc::from(std::fs::read(evidence_path(path)).unwrap());
        let limits = ClipDecodeLimits {
            max_input_bytes: bytes.len() as u64,
            ..ClipDecodeLimits::default()
        };
        let mut cursor = ClipFrameCursor::new(bytes, &limits).unwrap();
        let first = cursor.probe_first_frame(&mut || false).unwrap().unwrap();
        assert_eq!(first.color, expected);
        let after = cursor.next_frame(&mut || false).unwrap().unwrap();
        assert_eq!(after.pts, first.pts, "probe must rewind the cursor");
        assert_eq!(after.color, expected);
    }
}

#[test]
fn cursor_reports_identity_and_rotated_track_matrices() {
    let identity = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];
    let bytes: Arc<[u8]> = Arc::from(
        std::fs::read(evidence_path(
            "skill-audio-current-v1/project-sync/video.mp4",
        ))
        .unwrap(),
    );
    let limits = ClipDecodeLimits {
        max_input_bytes: bytes.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let cursor = ClipFrameCursor::new(bytes, &limits).unwrap();
    assert_eq!(cursor.metadata().track_matrix, Some(identity));

    let rotated: Arc<[u8]> =
        Arc::from(std::fs::read(evidence_path("clip-contract-fixtures-v1/rotated.mp4")).unwrap());
    let limits = ClipDecodeLimits {
        max_input_bytes: rotated.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let cursor = ClipFrameCursor::new(rotated, &limits).unwrap();
    assert_ne!(cursor.metadata().track_matrix, Some(identity));
}

#[test]
fn cursor_decodes_10bit_yuv420p_and_reports_sample_depth() {
    let bytes: Arc<[u8]> =
        Arc::from(std::fs::read(evidence_path("clip-contract-fixtures-v1/10bit.mp4")).unwrap());
    let limits = ClipDecodeLimits {
        max_input_bytes: bytes.len() as u64,
        ..ClipDecodeLimits::default()
    };
    let mut cursor = ClipFrameCursor::new(bytes, &limits).unwrap();
    assert_eq!(cursor.metadata().bit_depth, 10);
    let frame = cursor.next_frame(&mut || false).unwrap().unwrap();
    assert_eq!(frame.bit_depth, 10);
    assert_eq!((frame.width, frame.height), (320, 180));
    assert_eq!(
        frame.planes.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![320 * 180 * 2, 160 * 90 * 2, 160 * 90 * 2]
    );
    assert!(matches!(
        frame.color.range,
        rve_media::clip_color::Range::Limited
    ));
    // The retained fixture is a CRF-0 10-bit encode of frame 0: shifting the
    // little-endian u16 samples reproduces the independent 8-bit reference.
    let reference = std::fs::read(evidence_path("clip-import-reference-v1/reference.yuv")).unwrap();
    let plane_samples = 320 * 180 + 2 * 160 * 90;
    let shifted: Vec<u8> = frame
        .planes
        .iter()
        .flat_map(|plane| {
            plane
                .chunks_exact(2)
                .map(|pair| ((u16::from_le_bytes([pair[0], pair[1]]) >> 2) & 0xff) as u8)
        })
        .collect();
    assert_eq!(shifted.len(), plane_samples);
    assert_eq!(&shifted[..], &reference[..plane_samples]);
}
