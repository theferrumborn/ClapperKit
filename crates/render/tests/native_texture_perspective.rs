use rve_render::scene3d::{
    clip::{ClipVertex, clip_triangle},
    raster::{RasterTriangle3d, RasterVertex3d},
    texture::OpaqueTexture3d,
};

fn edge(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

fn screen(clip: [f64; 4], size: [u32; 2]) -> [f64; 2] {
    [
        f64::from(size[0]) * (clip[0] / clip[3] + 1.0) * 0.5,
        f64::from(size[1]) * (1.0 - clip[1] / clip[3]) * 0.5,
    ]
}

fn analytic_uv(vertices: [ClipVertex<2>; 3], p: [f64; 2], size: [u32; 2]) -> [f64; 2] {
    let points = vertices.map(|vertex| screen(vertex.clip, size));
    let area = edge(points[0], points[1], points[2]);
    let lambda = [
        edge(points[1], points[2], p) / area,
        edge(points[2], points[0], p) / area,
        edge(points[0], points[1], p) / area,
    ];
    let weighted_w =
        std::array::from_fn::<_, 3, _>(|index| lambda[index] / vertices[index].clip[3]);
    let denominator: f64 = weighted_w.iter().sum();
    std::array::from_fn(|axis| {
        (0..3)
            .map(|index| weighted_w[index] * vertices[index].attributes[axis])
            .sum::<f64>()
            / denominator
    })
}

fn close(actual: f32, expected: f64) {
    assert!(
        (f64::from(actual) - expected).abs() < 2.0e-5,
        "{actual} != {expected}"
    );
}

#[test]
fn clipped_uvs_remain_perspective_correct_and_sample_top_left_texture() {
    // One source vertex crosses the left homogeneous plane; unequal W makes affine UVs observably wrong.
    let source = [
        ClipVertex {
            clip: [-2.0, -0.8, 0.25, 1.0],
            attributes: [0.0, 0.0],
        },
        ClipVertex {
            clip: [1.5, -0.8, 1.0, 2.0],
            attributes: [1.0, 0.0],
        },
        ClipVertex {
            clip: [0.2, 0.8, 0.5, 1.0],
            attributes: [0.2, 1.0],
        },
    ];
    let clipped = clip_triangle(source).expect("source triangle should clip");
    assert!(
        clipped.vertex_count() > 3,
        "the test must exercise generated clip vertices"
    );

    let size = [64, 64];
    let mut compared = None;
    let mut triangles_with_samples = 0;
    let mut total_samples = 0;
    for triangle in clipped.triangles() {
        let vertices = triangle.map(|vertex| RasterVertex3d {
            clip: vertex.clip.map(|component| component as f32),
            attributes: vertex.attributes.map(|attribute| attribute as f32),
        });
        let Some(raster) =
            RasterTriangle3d::new(vertices, size, false, false).expect("clipped triangle is valid")
        else {
            continue;
        };

        let [x0, y0, x1, y1] = raster.pixel_bounds();
        let mut triangle_samples = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let Some(fragment) = raster.sample(x, y) else {
                    continue;
                };
                let expected = analytic_uv(source, [f64::from(x) + 0.5, f64::from(y) + 0.5], size);
                close(fragment.attributes[0], expected[0]);
                close(fragment.attributes[1], expected[1]);
                if compared.is_none() {
                    compared = Some((fragment.attributes, expected));
                }
                triangle_samples += 1;
            }
        }
        if triangle_samples > 0 {
            triangles_with_samples += 1;
            total_samples += triangle_samples;
        }
    }
    // Cover both sides of the clipped fan, not only its first covered pixel.
    assert!(triangles_with_samples >= 2 && total_samples > 100);
    let (raster_uv, expected_uv) = compared.expect("the clipped fan must cover a raster sample");

    // Four distinct opaque texels make row orientation and the center seam observable.
    let texture = OpaqueTexture3d::from_rgba8(
        2,
        2,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, // top row: red, green
            0, 0, 255, 255, 255, 255, 255, 255, // bottom row: blue, white
        ],
        1024,
    )
    .expect("opaque checker texture");
    let raster_color = texture
        .sample_clamped(raster_uv)
        .expect("rasterized UV is finite");
    let analytic_color = texture
        .sample_clamped([expected_uv[0] as f32, expected_uv[1] as f32])
        .expect("analytic UV is finite");
    for channel in 0..4 {
        assert!((raster_color[channel] - analytic_color[channel]).abs() < 2.0e-5);
    }
    let texel_centers = [
        ([0.25, 0.25], [1.0, 0.0, 0.0, 1.0]),
        ([0.75, 0.25], [0.0, 1.0, 0.0, 1.0]),
        ([0.25, 0.75], [0.0, 0.0, 1.0, 1.0]),
        ([0.75, 0.75], [1.0, 1.0, 1.0, 1.0]),
    ];
    for (uv, expected) in texel_centers {
        let sampled = texture
            .sample_clamped(uv)
            .expect("finite texture coordinate");
        for channel in 0..4 {
            assert!((sampled[channel] - expected[channel]).abs() < 1.0e-6);
        }
    }
    let seam = texture.sample_clamped([0.5, 0.5]).unwrap();
    for value in seam.iter().take(3) {
        assert!((*value - 0.5).abs() < 1.0e-6);
    }
    assert_eq!(seam[3], 1.0);

    // Normalized edges clamp to the edge texels, so sampling does not wrap across seams.
    assert_eq!(
        texture.sample_clamped([0.0, 0.0]).unwrap(),
        texture.sample_clamped([0.25, 0.25]).unwrap()
    );
    assert_eq!(
        texture.sample_clamped([1.0, 1.0]).unwrap(),
        texture.sample_clamped([0.75, 0.75]).unwrap()
    );
}
