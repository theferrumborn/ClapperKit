use rve_media::clip_color::{
    ChromaPolicy, ChromaSiting, ClipColorError, ColorDescription, ColorLimits, Matrix, Plane,
    Primaries, Range, Transfer, Yuv420, yuv420_to_srgb_rgba,
};

fn color() -> ColorDescription {
    ColorDescription {
        primaries: Primaries::Bt709,
        transfer: Transfer::Bt709,
        matrix: Matrix::Bt709,
        range: Range::Limited,
        chroma_siting: ChromaSiting::Centered,
    }
}

fn limits() -> ColorLimits {
    ColorLimits {
        max_pixels: 100,
        max_output_bytes: 400,
        max_input_span_bytes: 400,
    }
}

fn single(y: u8, u: u8, v: u8) -> Vec<u8> {
    let ys = [y];
    let us = [u];
    let vs = [v];
    let frame = Yuv420 {
        width: 1,
        height: 1,
        y: Plane {
            data: &ys,
            stride: 1,
        },
        u: Plane {
            data: &us,
            stride: 1,
        },
        v: Plane {
            data: &vs,
            stride: 1,
        },
        color: color(),
    };
    yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()).unwrap()
}

#[test]
fn rec709_range_transfer_and_opaque_alpha_have_known_results() {
    // Golden values were independently calculated with 60-digit Decimal math.
    assert_eq!(single(16, 128, 128), [0, 0, 0, 255]);
    assert_eq!(single(235, 128, 128), [255, 255, 255, 255]);
    assert_eq!(single(126, 128, 128), [140, 140, 140, 255]);
    assert_eq!(single(81, 128, 128), [90, 90, 90, 255]);
    assert_eq!(single(63, 102, 240), [255, 2, 0, 255]);
    // Headroom and footroom are clamped after the matrix, not rejected.
    assert_eq!(single(0, 128, 128), [0, 0, 0, 255]);
    assert_eq!(single(255, 128, 128), [255, 255, 255, 255]);
}

#[test]
fn centered_bilinear_chroma_handles_odd_edges_and_padded_planes() {
    // Different padding bytes prove they are not interpreted as visible samples.
    let y = [16, 40, 90, 7, 120, 165, 235, 7, 20, 128, 220];
    let u = [16, 240, 9, 200, 80];
    let v = [240, 16, 5, 80, 200];
    let frame = Yuv420 {
        width: 3,
        height: 3,
        y: Plane {
            data: &y,
            stride: 4,
        },
        u: Plane {
            data: &u,
            stride: 3,
        },
        v: Plane {
            data: &v,
            stride: 3,
        },
        color: color(),
    };
    let actual = yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()).unwrap();
    // Independent Decimal oracle checks both interpolation weights and transfer.
    assert_eq!(
        actual,
        [
            206, 0, 0, 255, 140, 23, 0, 255, 0, 117, 210, 255, 251, 111, 0, 255, 242, 170, 120,
            255, 204, 255, 255, 255, 0, 10, 75, 255, 143, 138, 176, 255, 255, 231, 240, 255,
        ]
    );
}

#[test]
fn metadata_requires_explicit_supported_color_and_siting() {
    let ys = [81];
    let cs = [128];
    let mut frame = Yuv420 {
        width: 1,
        height: 1,
        y: Plane {
            data: &ys,
            stride: 1,
        },
        u: Plane {
            data: &cs,
            stride: 1,
        },
        v: Plane {
            data: &cs,
            stride: 1,
        },
        color: color(),
    };
    frame.color.chroma_siting = ChromaSiting::Unspecified;
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::UnsupportedChromaSiting)
    );
    assert_eq!(
        yuv420_to_srgb_rgba(
            &frame,
            ChromaPolicy::AssumeCenteredWhenUnspecified,
            limits()
        )
        .unwrap(),
        [90, 90, 90, 255]
    );
    frame.color.chroma_siting = ChromaSiting::Other;
    assert_eq!(
        yuv420_to_srgb_rgba(
            &frame,
            ChromaPolicy::AssumeCenteredWhenUnspecified,
            limits()
        ),
        Err(ClipColorError::UnsupportedChromaSiting)
    );
    frame.color.chroma_siting = ChromaSiting::Centered;
    frame.color.range = Range::Unspecified;
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::UnsupportedColor)
    );
    // Full-range BT.709 is supported and uses normalized 0..255 sample scaling.
    frame.color.range = Range::Full;
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()).unwrap(),
        [96, 96, 96, 255]
    );
    frame.color = color();
    frame.color.transfer = Transfer::Unspecified;
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::UnsupportedColor)
    );
    frame.color = color();
    frame.color.primaries = Primaries::Other(9);
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::UnsupportedColor)
    );
    frame.color = color();
    frame.color.matrix = Matrix::Unspecified;
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::UnsupportedColor)
    );
}

#[test]
fn planes_dimensions_and_output_budgets_are_checked_before_allocation() {
    let y = [16u8; 4];
    let chroma = [128u8];
    let mut frame = Yuv420 {
        width: 2,
        height: 2,
        y: Plane {
            data: &y,
            stride: 2,
        },
        u: Plane {
            data: &chroma,
            stride: 1,
        },
        v: Plane {
            data: &chroma,
            stride: 1,
        },
        color: color(),
    };
    assert_eq!(
        yuv420_to_srgb_rgba(
            &frame,
            ChromaPolicy::RequireCentered,
            ColorLimits {
                max_pixels: 3,
                max_output_bytes: 16,
                max_input_span_bytes: 6,
            }
        ),
        Err(ClipColorError::Limit)
    );
    assert_eq!(
        yuv420_to_srgb_rgba(
            &frame,
            ChromaPolicy::RequireCentered,
            ColorLimits {
                max_pixels: 4,
                max_output_bytes: 15,
                max_input_span_bytes: 6,
            }
        ),
        Err(ClipColorError::Limit)
    );
    assert_eq!(
        yuv420_to_srgb_rgba(
            &frame,
            ChromaPolicy::RequireCentered,
            ColorLimits {
                max_pixels: 4,
                max_output_bytes: 16,
                max_input_span_bytes: 5,
            }
        ),
        Err(ClipColorError::Limit)
    );
    assert!(
        yuv420_to_srgb_rgba(
            &frame,
            ChromaPolicy::RequireCentered,
            ColorLimits {
                max_pixels: 4,
                max_output_bytes: 16,
                max_input_span_bytes: 6,
            }
        )
        .is_ok()
    );
    frame.y.stride = 1;
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::InvalidPlane)
    );
    frame.y.stride = usize::MAX;
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::Overflow)
    );
    frame.y.stride = 2;
    frame.u.data = &[];
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::InvalidPlane)
    );
    frame.width = 0;
    assert_eq!(
        yuv420_to_srgb_rgba(&frame, ChromaPolicy::RequireCentered, limits()),
        Err(ClipColorError::EmptyImage)
    );
}
