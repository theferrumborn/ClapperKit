//! Native float surfaces must sample their own pixel centers without coordinate leakage.
#[cfg(feature = "gpu")]
use super::*;
#[cfg(feature = "gpu")]
use serde_json::json;

#[test]
fn native_pixel_centers_do_not_need_a_divide_multiply_round_trip() {
    // Reciprocal lowering of /48 can move exact centers into a neighboring row.
    let reciprocal = 1.0_f32 / 48.0;
    let old_position = (12.5_f32 * reciprocal) * 48.0 - 0.5;
    assert_eq!(old_position.to_bits(), 12.0_f32.to_bits() + 1);
    assert!(old_position > 12.0);
    for extent in [3_u32, 7, 48, 257, 1080, 2160, 8192] {
        for pixel in 0..extent {
            // All admitted canvas centers here are exactly representable in f32.
            let local = pixel as f32 + 0.5;
            assert_eq!(local - 0.5, pixel as f32);
        }
    }
}

#[cfg(feature = "gpu")]
#[test]
fn native_child_sampling_preserves_raw_transparent_neighbors_on_gpu() {
    let source: Scene = serde_json::from_value(json!({
        "schema_version":5,"name":"native float center regression","width":64,"height":48,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,"fonts":[],
        "background":[0,0,0,0],"layers":[{
            "id":"colored-row","content":{"type":"rect","width":3,"height":1},
            "transform":{"x":37,"y":13},"color":[0.9,0.2,0.6,0.37]
        }]
    }))
    .unwrap();
    let mut wrapped = source.clone();
    wrapped.name = "native float center wrapped".into();
    wrapped.compositions = vec![rve_scene::Composition {
        id: "native-child".into(),
        width: source.width,
        height: source.height,
        duration_frames: source.duration_frames,
        seed: 0,
        background: source.background,
        font_scope: None,
        layers: source.layers.clone(),
        camera: None,
        rig: None,
        pixel_canvas: None,
    }];
    wrapped.layers = vec![
        serde_json::from_value(json!({
            "id":"owner","content":{"type":"composition","composition":"native-child"},
            "color":[1,1,1,1]
        }))
        .unwrap(),
    ];
    let mut a =
        Renderer::new_with_inputs(&source, RendererInputs::default(), Backend::Gpu).unwrap();
    let mut b =
        Renderer::new_with_inputs(&wrapped, RendererInputs::default(), Backend::Gpu).unwrap();
    let direct = a.render(&source, 0).unwrap();
    let sampled = b.render(&wrapped, 0).unwrap();
    if let Some(path) = std::env::var_os("RVE_NATIVE_SAMPLING_CAPTURE_DIR") {
        // Optional development captures bind the same raw still fixture before and after fixes.
        let path = std::path::PathBuf::from(path);
        assert!(path.is_absolute());
        std::fs::write(path.join("standalone-after.rgba"), &direct.rgba).unwrap();
        std::fs::write(path.join("wrapped-after.rgba"), &sampled.rgba).unwrap();
    }
    // This is a raw-byte assertion: hidden RGB cannot hide a sampling leak in this fixture.
    assert_eq!(direct.rgba, sampled.rgba);
    for x in 37..40 {
        let start = ((12 * source.width + x) * 4) as usize;
        assert_eq!(&sampled.rgba[start..start + 4], &[0, 0, 0, 0]);
    }
}
