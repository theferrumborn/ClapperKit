//! Focused production-adapter tests against retained, independently decoded fixtures.
#![cfg(feature = "clip-decode")]

use std::path::PathBuf;

use rve_media::clip_decode::{
    ClipDecodeError, ClipDecodeLimits, DecodedClipFrame, decode_av1_mp4, decode_av1_mp4_cancellable,
};
use sha2::{Digest, Sha256};

fn evidence_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures")
        .join(relative)
}

fn collect_frames(path: &std::path::Path, limits: &ClipDecodeLimits) -> Vec<DecodedClipFrame> {
    let mut frames = Vec::new();
    let info = decode_av1_mp4(path, limits, |frame| {
        frames.push(frame.clone());
        Ok(())
    })
    .expect("fixture decodes");
    assert_eq!(info.frames as usize, frames.len());
    frames
}

#[test]
fn decodes_pinned_320x180_fixture_against_independent_plane_hashes() {
    let fixture = evidence_path("skill-audio-current-v1/project-sync/video.mp4");
    let reference: Vec<serde_json::Value> = serde_json::from_slice(
        &std::fs::read(evidence_path(
            "clip-import-reference-v1/reference-sha256.json",
        ))
        .expect("read retained reference hashes"),
    )
    .expect("parse retained reference hashes");
    let limits = ClipDecodeLimits::default();
    let mut frames = Vec::new();
    let info = decode_av1_mp4(&fixture, &limits, |frame| {
        frames.push(frame.clone());
        Ok(())
    })
    .expect("fixture decodes");
    assert_eq!(info.width, 320);
    assert_eq!(info.height, 180);
    assert_eq!((info.time_base_num, info.time_base_den), (1, 30_000));
    assert_eq!(info.frames, 150);
    assert_eq!(frames.len(), 150);
    assert_eq!(reference.len(), 150);
    for (index, (frame, expected)) in frames.iter().zip(&reference).enumerate() {
        assert_eq!(frame.index, index as u64);
        assert_eq!(frame.width, 320);
        assert_eq!(frame.height, 180);
        assert_eq!(frame.pts, expected["pts"].as_i64(), "pts at {index}");
        assert_eq!(
            frame.plane_dimensions,
            vec![(320, 180), (160, 90), (160, 90)]
        );
        let hashes = frame
            .planes
            .iter()
            .map(|plane| format!("{:x}", Sha256::digest(plane)))
            .collect::<Vec<_>>();
        let expected_hashes = expected["sha256_yuv"]
            .as_array()
            .expect("reference hash array");
        assert_eq!(
            hashes.len(),
            expected_hashes.len(),
            "plane count at {index}"
        );
        for (plane, expected_hash) in hashes.iter().zip(expected_hashes) {
            assert_eq!(
                plane,
                expected_hash.as_str().expect("reference hash string"),
                "plane hash at {index}"
            );
        }
    }
}

#[test]
fn decodes_pinned_1080p_fixture_with_exact_frame_count_and_pts() {
    let fixture = evidence_path("skill-create-current-v1/project/probe.mp4");
    let frames = collect_frames(&fixture, &ClipDecodeLimits::default());
    assert_eq!(frames.len(), 12);
    assert_eq!((frames[0].width, frames[0].height), (1920, 1080));
    assert_eq!(frames.iter().map(|frame| frame.pts).collect::<Vec<_>>(), {
        (0_i64..12).map(Some).collect::<Vec<_>>()
    });
}

#[test]
fn enforces_input_picture_packet_frame_and_cancellation_budgets() {
    let fixture = evidence_path("skill-audio-current-v1/project-sync/video.mp4");

    let too_small_input = ClipDecodeLimits {
        max_input_bytes: 16,
        ..Default::default()
    };
    assert!(matches!(
        decode_av1_mp4(&fixture, &too_small_input, |_| Ok(())),
        Err(ClipDecodeError::Limit("input file exceeds max_input_bytes"))
    ));

    let too_small_picture = ClipDecodeLimits {
        max_luma_samples: 320 * 180 - 1,
        ..Default::default()
    };
    assert!(matches!(
        decode_av1_mp4(&fixture, &too_small_picture, |_| Ok(())),
        Err(ClipDecodeError::Limit(
            "clip picture area exceeds max_luma_samples"
        ))
    ));

    let too_few_packets = ClipDecodeLimits {
        max_packets: 10,
        ..Default::default()
    };
    // The bounded demuxer rejects the aggregate sample count while opening the
    // container, before this adapter's per-packet guard can fire.
    let error = decode_av1_mp4(&fixture, &too_few_packets, |_| Ok(())).unwrap_err();
    assert!(
        matches!(
            &error,
            ClipDecodeError::Container(message)
                if message.contains("sample") || message.contains("limit")
        ),
        "unexpected packet-budget error: {error}"
    );

    let too_few_frames = ClipDecodeLimits {
        max_frames: 149,
        ..Default::default()
    };
    assert!(matches!(
        decode_av1_mp4(&fixture, &too_few_frames, |_| Ok(())),
        Err(ClipDecodeError::Limit(
            "clip frame count exceeds max_frames"
        ))
    ));

    let mut calls = 0_u32;
    assert!(matches!(
        decode_av1_mp4_cancellable(
            &fixture,
            &ClipDecodeLimits::default(),
            || {
                calls += 1;
                calls > 1
            },
            |_| Ok(())
        ),
        Err(ClipDecodeError::Cancelled)
    ));
}
