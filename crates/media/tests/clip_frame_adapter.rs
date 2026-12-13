use rve_core::{FrameRate, FrameSample};
use rve_media::{
    clip_color::{
        ChromaPolicy, ChromaSiting, ColorDescription, ColorLimits, Matrix, Plane, Primaries, Range,
        Transfer, Yuv420,
    },
    clip_frame_adapter::{
        DecodeBudget, DecodedFrameSource, DecodedYuvFrame, FrameAdapterError, ResolvedClipFrame,
        resolve_clip_frame,
    },
    clip_timeline::{ClipTimeMap, PresentationFrame, PresentationIndex},
};

#[derive(Default)]
struct Source {
    calls: Vec<usize>,
    mismatch: u8,
    fail: bool,
    black: [u8; 4],
    white: [u8; 4],
    chroma: [u8; 1],
}

impl Source {
    fn fixture() -> Self {
        Self {
            black: [16; 4],
            white: [235; 4],
            chroma: [128],
            ..Self::default()
        }
    }
}

impl DecodedFrameSource for Source {
    fn decode_frame(
        &mut self,
        index: usize,
        _: DecodeBudget,
    ) -> Result<DecodedYuvFrame<'_>, String> {
        self.calls.push(index);
        if self.fail {
            return Err("decoder refused".into());
        }
        let (mut pts, mut duration) = match index {
            0 => (-2, 2),
            1 => (1, 2),
            _ => return Err("invalid index".into()),
        };
        let mut timescale = 1;
        let mut width = 2;
        let mut y_stride = 2;
        match self.mismatch {
            1 => pts += 1,
            2 => duration += 1,
            3 => timescale += 1,
            4 => width = 1,
            5 => y_stride = 1,
            _ => {}
        }
        Ok(DecodedYuvFrame {
            pts,
            duration,
            timescale,
            pixels: Yuv420 {
                width,
                height: 2,
                y: Plane {
                    data: if index == 0 { &self.black } else { &self.white },
                    stride: y_stride,
                },
                u: Plane {
                    data: &self.chroma,
                    stride: 1,
                },
                v: Plane {
                    data: &self.chroma,
                    stride: 1,
                },
                color: ColorDescription {
                    primaries: Primaries::Bt709,
                    transfer: Transfer::Bt709,
                    matrix: Matrix::Bt709,
                    range: Range::Limited,
                    chroma_siting: ChromaSiting::Centered,
                },
            },
        })
    }
}

fn setup() -> (ClipTimeMap, PresentationIndex, DecodeBudget) {
    let map = ClipTimeMap::new(0, 7, -2, 3, 1, FrameRate::new(1, 1).unwrap(), 1, 1).unwrap();
    let index = PresentationIndex::new(
        vec![
            PresentationFrame {
                pts: -2,
                duration: 2,
            },
            PresentationFrame {
                pts: 1,
                duration: 2,
            },
        ]
        .into_boxed_slice(),
        1,
        1024,
    )
    .unwrap();
    let budget = DecodeBudget {
        color: ColorLimits {
            max_pixels: 4,
            max_output_bytes: 16,
            max_input_span_bytes: 6,
        },
        max_snapshot_bytes: 16,
    };
    (map, index, budget)
}

fn resolve(
    map: &ClipTimeMap,
    index: &PresentationIndex,
    source: &mut Source,
    frame: u64,
    budget: DecodeBudget,
) -> Result<ResolvedClipFrame, FrameAdapterError> {
    resolve_clip_frame(
        map,
        index,
        FrameSample::integer(frame),
        source,
        [2, 2],
        ChromaPolicy::RequireCentered,
        budget,
    )
}

#[test]
fn selects_vfr_frames_and_preserves_immutable_snapshot_across_nonmonotonic_calls() {
    let (map, index, budget) = setup();
    let mut source = Source::fixture();
    let first = match resolve(&map, &index, &mut source, 0, budget).unwrap() {
        ResolvedClipFrame::Frame { interval, snapshot } => {
            assert_eq!(interval, index.frames()[0]);
            snapshot
        }
        other => panic!("unexpected selection: {other:?}"),
    };
    assert_eq!(first.rgba(), &[0, 0, 0, 255].repeat(4));
    assert!(matches!(
        resolve(&map, &index, &mut source, 2, budget).unwrap(),
        ResolvedClipFrame::Gap
    ));
    let white = match resolve(&map, &index, &mut source, 3, budget).unwrap() {
        ResolvedClipFrame::Frame { snapshot, .. } => snapshot,
        other => panic!("unexpected selection: {other:?}"),
    };
    assert_eq!(white.rgba(), &[255, 255, 255, 255].repeat(4));
    let again = match resolve(&map, &index, &mut source, 0, budget).unwrap() {
        ResolvedClipFrame::Frame { snapshot, .. } => snapshot,
        other => panic!("unexpected selection: {other:?}"),
    };
    assert_eq!(first.identity(), again.identity());
    assert_ne!(first.identity(), white.identity());
    assert_eq!(first.rgba(), &[0, 0, 0, 255].repeat(4));
    assert!(matches!(
        resolve(&map, &index, &mut source, 5, budget).unwrap(),
        ResolvedClipFrame::AfterTrim
    ));
    assert!(matches!(
        resolve(&map, &index, &mut source, 7, budget).unwrap(),
        ResolvedClipFrame::OutsideScene
    ));
    // No decoder calls occur for gaps, after-trim or out-of-scene samples.
    assert_eq!(source.calls, [0, 1, 0]);
}

#[test]
fn rejects_metadata_stride_source_failure_and_budgets() {
    let (map, index, budget) = setup();
    for mismatch in 1..=4 {
        let mut source = Source {
            mismatch,
            ..Source::fixture()
        };
        assert!(matches!(
            resolve(&map, &index, &mut source, 0, budget),
            Err(FrameAdapterError::MetadataMismatch)
        ));
    }
    let mut bad_stride = Source {
        mismatch: 5,
        ..Source::fixture()
    };
    assert!(matches!(
        resolve(&map, &index, &mut bad_stride, 0, budget),
        Err(FrameAdapterError::Color(_))
    ));
    let mut failing = Source {
        fail: true,
        ..Source::fixture()
    };
    assert!(matches!(
        resolve(&map, &index, &mut failing, 0, budget),
        Err(FrameAdapterError::Source(_))
    ));
    let mut no_decode = Source::fixture();
    let mut small = budget;
    small.max_snapshot_bytes = 15;
    assert!(matches!(
        resolve(&map, &index, &mut no_decode, 0, small),
        Err(FrameAdapterError::Color(_))
    ));
    assert!(no_decode.calls.is_empty());
    small = budget;
    small.color.max_input_span_bytes = 5;
    assert!(matches!(
        resolve(&map, &index, &mut no_decode, 0, small),
        Err(FrameAdapterError::Color(_))
    ));
    // An impossible input span is rejected without calling the decoder.
    assert!(no_decode.calls.is_empty());
}

#[test]
fn odd_dimensions_use_rounded_up_chroma_in_input_preflight() {
    let (map, index, mut budget) = setup();
    budget.color.max_pixels = 9;
    budget.color.max_output_bytes = 36;
    budget.max_snapshot_bytes = 36;
    budget.color.max_input_span_bytes = 16;
    let mut source = Source::fixture();
    // A 3×3 image needs nine luma and two 2×2 chroma planes: 17 bytes.
    assert!(matches!(
        resolve_clip_frame(
            &map,
            &index,
            FrameSample::integer(0),
            &mut source,
            [3, 3],
            ChromaPolicy::RequireCentered,
            budget
        ),
        Err(FrameAdapterError::Color(_))
    ));
    assert!(source.calls.is_empty());
}

#[test]
fn renderer_hard_limits_are_checked_before_decode() {
    let (map, index, mut budget) = setup();
    budget.color.max_pixels = u64::MAX;
    budget.color.max_output_bytes = u64::MAX;
    budget.color.max_input_span_bytes = u64::MAX;
    budget.max_snapshot_bytes = u64::MAX;
    let mut source = Source::fixture();
    // These violate the renderer dimension ceiling and its separate byte ceiling.
    for dimensions in [[16_385, 1], [16_384, 16_384]] {
        assert!(matches!(
            resolve_clip_frame(
                &map,
                &index,
                FrameSample::integer(0),
                &mut source,
                dimensions,
                ChromaPolicy::RequireCentered,
                budget
            ),
            Err(FrameAdapterError::Snapshot(_))
        ));
    }
    assert!(source.calls.is_empty());
}
