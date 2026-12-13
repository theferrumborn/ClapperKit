use rve_core::{FrameRate, FrameSample};
use rve_media::clip_timeline::{
    ClipSelection, ClipTimeMap, ClipTimelineError, PresentationFrame, PresentationIndex,
};

#[test]
fn shared_core_and_media_paths_use_the_same_presentation_contract() {
    // Existing media callers and future renderer callers exchange one concrete type.
    let frame = rve_core::clip_timeline::PresentationFrame {
        pts: -1,
        duration: 2,
    };
    let index = PresentationIndex::new(vec![frame].into_boxed_slice(), 1, 1024).unwrap();
    let map = rve_core::clip_timeline::ClipTimeMap::new(
        0,
        1,
        -1,
        1,
        1,
        FrameRate::new(1, 1).unwrap(),
        1,
        1,
    )
    .unwrap();
    assert_eq!(
        map.select(FrameSample::integer(0), &index),
        Ok(ClipSelection::Frame { index: 0, pts: -1 })
    );
}

fn index(frames: &[(i64, u64)], timescale: u32) -> PresentationIndex {
    let entries: Box<[_]> = frames
        .iter()
        .map(|&(pts, duration)| PresentationFrame { pts, duration })
        .collect();
    PresentationIndex::new(entries, timescale, 1024).unwrap()
}

#[test]
fn vfr_negative_pts_fractional_samples_gaps_and_trim_are_half_open() {
    let frames = index(&[(-10, 4), (-6, 3), (-1, 2), (4, 10)], 3);
    let map = ClipTimeMap::new(10, 22, -8, 8, 3, FrameRate::new(2, 1).unwrap(), 1, 1).unwrap();
    assert_eq!(
        map.select(FrameSample::integer(9), &frames).unwrap(),
        ClipSelection::OutsideScene
    );
    assert_eq!(
        map.select(FrameSample::integer(10), &frames).unwrap(),
        ClipSelection::Frame { index: 0, pts: -10 }
    );
    // At 11 + 1/3 frames the exact source position is -6, not -7.
    assert_eq!(
        map.select(FrameSample::new(11, 1, 3).unwrap(), &frames)
            .unwrap(),
        ClipSelection::Frame { index: 1, pts: -6 }
    );
    assert_eq!(
        map.select(FrameSample::integer(14), &frames).unwrap(),
        ClipSelection::Gap
    );
    assert_eq!(
        map.select(FrameSample::integer(18), &frames).unwrap(),
        ClipSelection::Frame { index: 3, pts: 4 }
    );
    assert_eq!(
        map.select(FrameSample::new(20, 2, 3).unwrap(), &frames)
            .unwrap(),
        ClipSelection::AfterTrim
    );
    assert_eq!(
        map.select(FrameSample::integer(22), &frames).unwrap(),
        ClipSelection::OutsideScene
    );
}

#[test]
fn speed_and_fractional_fps_match_independent_integer_oracle() {
    let frames = index(
        &[(-100, 7), (-93, 11), (-80, 23), (-50, 90), (41, 200)],
        600,
    );
    let fps = FrameRate::new(30000, 1001).unwrap();
    let map = ClipTimeMap::new(7, 80, -95, 200, 600, fps, 3, 2).unwrap();
    for whole in 7..80u64 {
        for (num, den) in [(0u32, 1u32), (1, 2), (2, 3)] {
            let sample = FrameSample::new(whole, num, den).unwrap();
            // This small independent expression fits i128 without cancellation.
            let phase = i128::from(whole - 7) * i128::from(den) + i128::from(num);
            let position_num = -95i128 * (i128::from(den) * 30000 * 2) + phase * 1001 * 600 * 3;
            let divisor = i128::from(den) * 30000 * 2;
            let expected = if position_num >= 200 * divisor {
                ClipSelection::AfterTrim
            } else {
                match frames.frames().iter().enumerate().find(|(_, frame)| {
                    position_num >= i128::from(frame.pts) * divisor
                        && position_num
                            < (i128::from(frame.pts) + i128::from(frame.duration)) * divisor
                }) {
                    Some((i, frame)) => ClipSelection::Frame {
                        index: i,
                        pts: frame.pts,
                    },
                    None => ClipSelection::Gap,
                }
            };
            assert_eq!(
                map.select(sample, &frames).unwrap(),
                expected,
                "frame {whole}, {num}/{den}"
            );
        }
    }
}

#[test]
fn invalid_or_ambiguous_inputs_fail_closed_and_budget_is_enforced() {
    let frame = PresentationFrame {
        pts: 0,
        duration: 1,
    };
    assert!(matches!(
        PresentationIndex::new(vec![frame].into_boxed_slice(), 0, 1024),
        Err(ClipTimelineError::InvalidRate)
    ));
    assert!(matches!(
        PresentationIndex::new(vec![frame].into_boxed_slice(), 1, 0),
        Err(ClipTimelineError::IndexBudget)
    ));
    assert!(matches!(
        PresentationIndex::new(
            vec![PresentationFrame {
                pts: 0,
                duration: 0
            }]
            .into_boxed_slice(),
            1,
            1024
        ),
        Err(ClipTimelineError::EmptyFrame)
    ));
    for frames in [
        vec![frame, frame],
        vec![
            PresentationFrame {
                pts: 1,
                duration: 1,
            },
            frame,
        ],
        vec![
            PresentationFrame {
                pts: -1,
                duration: 3,
            },
            frame,
        ],
    ] {
        assert!(matches!(
            PresentationIndex::new(frames.into_boxed_slice(), 1, 1024),
            Err(ClipTimelineError::AmbiguousPresentation)
        ));
    }
    assert!(matches!(
        ClipTimeMap::new(0, 1, 0, 1, 0, FrameRate::new(30, 1).unwrap(), 1, 1),
        Err(ClipTimelineError::InvalidRate)
    ));
    assert!(matches!(
        ClipTimeMap::new(1, 1, 0, 1, 1, FrameRate::new(30, 1).unwrap(), 1, 1),
        Err(ClipTimelineError::InvalidWindow)
    ));
    assert!(matches!(
        ClipTimeMap::new(0, 1, 0, 0, 1, FrameRate::new(30, 1).unwrap(), 1, 1),
        Err(ClipTimelineError::InvalidWindow)
    ));
}

#[test]
fn extreme_signed_pts_and_checked_overflow_never_wrap() {
    let frames = index(&[(i64::MIN, 2), (i64::MAX, u64::MAX)], 1);
    let map = ClipTimeMap::new(
        0,
        3,
        i64::MIN,
        i64::MAX,
        1,
        FrameRate::new(1, 1).unwrap(),
        1,
        1,
    )
    .unwrap();
    assert_eq!(
        map.select(FrameSample::integer(0), &frames).unwrap(),
        ClipSelection::Frame {
            index: 0,
            pts: i64::MIN
        }
    );
    assert_eq!(
        map.select(FrameSample::integer(2), &frames).unwrap(),
        ClipSelection::Gap
    );

    let extreme = ClipTimeMap::new(
        0,
        u64::MAX,
        0,
        1,
        u32::MAX,
        FrameRate::new(1, u32::MAX).unwrap(),
        u32::MAX,
        1,
    )
    .unwrap();
    let extreme_index = index(&[(0, 1)], u32::MAX);
    assert_eq!(
        extreme.select(FrameSample::integer(u64::MAX - 1), &extreme_index),
        Ok(ClipSelection::AfterTrim)
    );
    assert_eq!(
        extreme.select(FrameSample::integer(0), &frames),
        Err(ClipTimelineError::TimebaseMismatch)
    );
}

#[test]
fn exact_wide_fallback_handles_representable_fraction_after_large_intermediates() {
    let expected = 4_611_686_083_925_641_554i64;
    let timescale = 4_294_967_231;
    let frames = index(&[(expected, 1)], timescale);
    let map = ClipTimeMap::new(
        0,
        (1u64 << 30) + 1,
        0,
        i64::MAX,
        timescale,
        FrameRate::new(4_294_967_189, 4_294_967_279).unwrap(),
        4_294_967_197,
        4_294_967_161,
    )
    .unwrap();
    let sample = FrameSample::new(1u64 << 30, 1, 4_294_967_291).unwrap();
    assert_eq!(
        map.select(sample, &frames).unwrap(),
        ClipSelection::Frame {
            index: 0,
            pts: expected
        }
    );
}
