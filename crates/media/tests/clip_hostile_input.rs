//! Deterministic hostile-input checks for the bounded clip decoder.
#![cfg(feature = "clip-decode")]

use std::path::PathBuf;
use std::sync::Arc;

use rve_media::clip_cursor::ClipFrameCursor;
use rve_media::clip_decode::{ClipDecodeLimits, decode_av1_mp4_bytes_cancellable};

fn fixture() -> Arc<[u8]> {
    Arc::from(
        std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("fixtures/skill-audio-current-v1/project-sync/video.mp4"),
        )
        .unwrap(),
    )
}

fn limits(input: &[u8]) -> ClipDecodeLimits {
    ClipDecodeLimits {
        max_input_bytes: input.len() as u64,
        ..ClipDecodeLimits::default()
    }
}

fn exercise_cursor(bytes: Arc<[u8]>) {
    let limits = limits(&bytes);
    let mut cursor = match ClipFrameCursor::new(bytes, &limits) {
        Ok(cursor) => cursor,
        Err(_) => return,
    };
    let metadata = cursor.metadata();
    assert!(metadata.width <= limits.max_width);
    assert!(metadata.height <= limits.max_height);
    assert!(metadata.time_base_den > 0);
    for _ in 0..5 {
        match cursor.next_frame(&mut || false) {
            Ok(Some(frame)) => {
                assert_eq!(frame.planes.len(), 3);
                assert_eq!(frame.plane_dimensions.len(), 3);
                for ((width, height), plane) in frame.plane_dimensions.iter().zip(&frame.planes) {
                    assert_eq!(plane.len(), (*width as usize) * (*height as usize));
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
}

fn exercise_eager(bytes: Vec<u8>) {
    let mut limits = limits(&bytes);
    limits.max_frames = 8;
    let _ = decode_av1_mp4_bytes_cancellable(bytes, &limits, &mut || false, |frame| {
        assert_eq!(frame.planes.len(), 3);
        for ((width, height), plane) in frame.plane_dimensions.iter().zip(&frame.planes) {
            assert_eq!(plane.len(), (*width as usize) * (*height as usize));
        }
        Ok(())
    });
}

#[test]
fn truncations_and_random_mutations_fail_closed_without_panicking() {
    let bytes = fixture();
    for length in [
        0,
        1,
        7,
        8,
        16,
        64,
        100,
        bytes.len() / 2,
        bytes.len().saturating_sub(1),
    ] {
        exercise_cursor(Arc::from(&bytes[..length.min(bytes.len())]));
        exercise_eager(bytes[..length.min(bytes.len())].to_vec());
    }

    let mut state = 0x9e37_79b9u32;
    for case in 0..32 {
        let mut mutated = bytes.to_vec();
        let flips = 1 + (case % 4);
        for _ in 0..flips {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let position = (state as usize) % mutated.len();
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            mutated[position] ^= (state as u8) | 1;
        }
        exercise_cursor(Arc::from(mutated.clone()));
        exercise_eager(mutated);
    }

    let mut random = vec![0_u8; 1024];
    let mut state = 0x1234_5678u32;
    for byte in &mut random {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
    exercise_cursor(Arc::from(random.clone()));
    exercise_eager(random);
}

#[test]
fn declared_input_picture_budgets_are_enforced_before_decode() {
    let bytes = fixture();
    let mut tiny = limits(&bytes);
    tiny.max_width = 1;
    assert!(
        ClipFrameCursor::new(bytes.clone(), &tiny).is_err(),
        "width cap must reject the fixture"
    );

    let mut tiny_input = limits(&bytes);
    tiny_input.max_input_bytes = 1;
    assert!(ClipFrameCursor::new(bytes, &tiny_input).is_err());
}
