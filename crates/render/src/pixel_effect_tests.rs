//! Explicit source-coordinate and morphology oracles for the actual CPU passes.

use crate::cpu::apply_pixel_effect;
use crate::{Backend, Renderer, RendererInputs, Scene};
use rve_scene::{Effect, OutlinePlacement, SampleEdge};
use serde_json::json;

const CLEAR: [f32; 4] = [0.; 4];
const RED: [f32; 4] = [1., 0., 0., 1.];
const BLUE: [f32; 4] = [0., 0., 1., 1.];

fn outline(radius_px: u8, placement: OutlinePlacement) -> Effect {
    Effect::AlphaOutline {
        radius_px,
        threshold: 0.5,
        color: RED,
        placement,
    }
}

fn apply(effect: &Effect, width: u32, height: u32, source: &[[f32; 4]]) -> Vec<[f32; 4]> {
    let mut layer = source.to_vec();
    let mut snapshot = vec![[0.125; 4]; source.len()];
    assert!(apply_pixel_effect(effect, None, width, height, &mut layer, &mut snapshot).unwrap());
    layer
}

fn point_source(width: u32, height: u32, point: [u32; 2]) -> Vec<[f32; 4]> {
    let mut source = vec![CLEAR; width as usize * height as usize];
    source[(point[1] * width + point[0]) as usize] = BLUE;
    source
}

fn assert_colors(pixels: &[[f32; 4]], width: u32, blue: &[[u32; 2]], red: &[[u32; 2]]) {
    for (index, pixel) in pixels.iter().enumerate() {
        let point = [index as u32 % width, index as u32 / width];
        let expected = if blue.contains(&point) {
            BLUE
        } else if red.contains(&point) {
            RED
        } else {
            CLEAR
        };
        assert_eq!(*pixel, expected, "pixel {point:?}");
    }
}

#[test]
fn actual_grid_pass_uses_literal_edge_selection_tables_for_transparent_and_clamp() {
    let source: Vec<[f32; 4]> = (0..5)
        .flat_map(|y| (0..7).map(move |x| [x as f32 / 8., y as f32 / 8., 0., 1.]))
        .collect();
    // Each table contains source linear indices; -1 explicitly denotes transparent output.
    let transparent = [
        -1, 9, 9, 9, 12, 12, 12, -1, 9, 9, 9, 12, 12, 12, -1, 23, 23, 23, 26, 26, 26, -1, 23, 23,
        23, 26, 26, 26, -1, -1, -1, -1, -1, -1, -1,
    ];
    let clamp = [
        7, 9, 9, 9, 12, 12, 12, 7, 9, 9, 9, 12, 12, 12, 21, 23, 23, 23, 26, 26, 26, 21, 23, 23, 23,
        26, 26, 26, 28, 30, 30, 30, 33, 33, 33,
    ];
    for (edge, table) in [
        (SampleEdge::Transparent, transparent),
        (SampleEdge::Clamp, clamp),
    ] {
        let output = apply(
            &Effect::PixelGrid {
                cell_px: [3, 2],
                origin_px: [-2, -2],
                edge,
            },
            7,
            5,
            &source,
        );
        for (index, selected) in table.into_iter().enumerate() {
            let expected = if selected < 0 {
                CLEAR
            } else {
                source[selected as usize]
            };
            assert_eq!(output[index], expected, "{edge:?} output index {index}");
        }
    }
}

#[test]
fn single_pixel_outline_uses_five_site_radius_one_and_thirteen_site_radius_two_disks() {
    let source = point_source(7, 7, [3, 3]);
    let radius_one = apply(&outline(1, OutlinePlacement::Outside), 7, 7, &source);
    assert_colors(&radius_one, 7, &[[3, 3]], &[[3, 2], [2, 3], [4, 3], [3, 4]]);
    let radius_two = apply(&outline(2, OutlinePlacement::Outside), 7, 7, &source);
    // Thirteen sites include the unchanged center and these twelve literal disk neighbors.
    assert_colors(
        &radius_two,
        7,
        &[[3, 3]],
        &[
            [3, 1],
            [2, 2],
            [3, 2],
            [4, 2],
            [1, 3],
            [2, 3],
            [4, 3],
            [5, 3],
            [2, 4],
            [3, 4],
            [4, 4],
            [3, 5],
        ],
    );
    let inside = apply(&outline(1, OutlinePlacement::Inside), 7, 7, &source);
    assert_colors(&inside, 7, &[], &[[3, 3]]);
    let both = apply(&outline(1, OutlinePlacement::Both), 7, 7, &source);
    assert_colors(&both, 7, &[], &[[3, 2], [2, 3], [3, 3], [4, 3], [3, 4]]);
}

#[test]
fn solid_rectangle_has_distinct_inside_outside_and_combined_border_sets() {
    let square = [
        [2, 2],
        [3, 2],
        [4, 2],
        [2, 3],
        [3, 3],
        [4, 3],
        [2, 4],
        [3, 4],
        [4, 4],
    ];
    let inner = [
        [2, 2],
        [3, 2],
        [4, 2],
        [2, 3],
        [4, 3],
        [2, 4],
        [3, 4],
        [4, 4],
    ];
    let outer = [
        [2, 1],
        [3, 1],
        [4, 1],
        [1, 2],
        [5, 2],
        [1, 3],
        [5, 3],
        [1, 4],
        [5, 4],
        [2, 5],
        [3, 5],
        [4, 5],
    ];
    let mut source = vec![CLEAR; 49];
    for [x, y] in square {
        source[(y * 7 + x) as usize] = BLUE;
    }
    assert_colors(
        &apply(&outline(1, OutlinePlacement::Outside), 7, 7, &source),
        7,
        &square,
        &outer,
    );
    assert_colors(
        &apply(&outline(1, OutlinePlacement::Inside), 7, 7, &source),
        7,
        &[[3, 3]],
        &inner,
    );
    let combined: Vec<[u32; 2]> = inner.into_iter().chain(outer).collect();
    assert_colors(
        &apply(&outline(1, OutlinePlacement::Both), 7, 7, &source),
        7,
        &[[3, 3]],
        &combined,
    );
}

#[test]
fn rectangular_hole_keeps_its_center_and_receives_an_inward_facing_outside_border() {
    let hole = [
        [3, 3],
        [4, 3],
        [5, 3],
        [3, 4],
        [4, 4],
        [5, 4],
        [3, 5],
        [4, 5],
        [5, 5],
    ];
    let mut source = vec![CLEAR; 81];
    let mut blue = Vec::new();
    for y in 1..=7 {
        for x in 1..=7 {
            if !hole.contains(&[x, y]) {
                source[(y * 9 + x) as usize] = BLUE;
                blue.push([x, y]);
            }
        }
    }
    let red = [
        [1, 0],
        [2, 0],
        [3, 0],
        [4, 0],
        [5, 0],
        [6, 0],
        [7, 0],
        [1, 8],
        [2, 8],
        [3, 8],
        [4, 8],
        [5, 8],
        [6, 8],
        [7, 8],
        [0, 1],
        [0, 2],
        [0, 3],
        [0, 4],
        [0, 5],
        [0, 6],
        [0, 7],
        [8, 1],
        [8, 2],
        [8, 3],
        [8, 4],
        [8, 5],
        [8, 6],
        [8, 7],
        [3, 3],
        [4, 3],
        [5, 3],
        [3, 4],
        [5, 4],
        [3, 5],
        [4, 5],
        [5, 5],
    ];
    let output = apply(&outline(1, OutlinePlacement::Outside), 9, 9, &source);
    assert_colors(&output, 9, &blue, &red);
    assert_eq!(output[4 * 9 + 4], CLEAR);
    // A single-pixel hole legitimately closes; dilation is not a promise of topology preservation.
    let mut narrow = vec![BLUE; 25];
    narrow[12] = CLEAR;
    let filled = apply(&outline(1, OutlinePlacement::Outside), 5, 5, &narrow);
    assert_eq!(filled[12], RED);
    for (index, pixel) in filled.iter().enumerate() {
        if index != 12 {
            assert_eq!(*pixel, BLUE);
        }
    }
}

#[test]
fn target_exterior_is_background_for_erosion_and_clips_dilation_without_wrapping_rows() {
    let full = vec![BLUE; 25];
    let border = [
        [0, 0],
        [1, 0],
        [2, 0],
        [3, 0],
        [4, 0],
        [0, 4],
        [1, 4],
        [2, 4],
        [3, 4],
        [4, 4],
        [0, 1],
        [0, 2],
        [0, 3],
        [4, 1],
        [4, 2],
        [4, 3],
    ];
    let interior = [
        [1, 1],
        [2, 1],
        [3, 1],
        [1, 2],
        [2, 2],
        [3, 2],
        [1, 3],
        [2, 3],
        [3, 3],
    ];
    assert_colors(
        &apply(&outline(1, OutlinePlacement::Inside), 5, 5, &full),
        5,
        &interior,
        &border,
    );
    assert_eq!(
        apply(&outline(2, OutlinePlacement::Outside), 5, 5, &full),
        full
    );
    let corner = point_source(5, 5, [0, 0]);
    assert_colors(
        &apply(&outline(2, OutlinePlacement::Outside), 5, 5, &corner),
        5,
        &[[0, 0]],
        &[[1, 0], [2, 0], [0, 1], [1, 1], [0, 2]],
    );
    for placement in [
        OutlinePlacement::Outside,
        OutlinePlacement::Inside,
        OutlinePlacement::Both,
    ] {
        assert_eq!(
            apply(&outline(2, placement), 5, 5, &[CLEAR; 25]),
            [CLEAR; 25]
        );
    }
}

#[test]
fn partial_alpha_inside_tint_and_outside_source_over_follow_literal_float_tables() {
    let source = [[0., 0.25, 0., 0.25], [0., 0., 0.5, 0.5], CLEAR];
    let effect = |placement| Effect::AlphaOutline {
        radius_px: 1,
        threshold: 0.5,
        color: [1., 0., 0., 0.5],
        placement,
    };
    // Inside mixes premultiplied blue with red*A while preserving the original alpha exactly.
    assert_eq!(
        apply(&effect(OutlinePlacement::Inside), 3, 1, &source),
        [[0., 0.25, 0., 0.25], [0.25, 0., 0.25, 0.5], CLEAR,]
    );
    // Outside red is behind the existing green: P=.25G+.5R*(1-.25), A=.25+.5*(1-.25).
    assert_eq!(
        apply(&effect(OutlinePlacement::Outside), 3, 1, &source),
        [
            [0.375, 0.25, 0., 0.625],
            [0., 0., 0.5, 0.5],
            [0.5, 0., 0., 0.5],
        ]
    );
    assert_eq!(
        apply(&effect(OutlinePlacement::Both), 3, 1, &source),
        [
            [0.375, 0.25, 0., 0.625],
            [0.25, 0., 0.25, 0.5],
            [0.5, 0., 0., 0.5],
        ]
    );
    let below = f32::from_bits(0.5_f32.to_bits() - 1);
    let subthreshold = [CLEAR, [0., 0., below, below], CLEAR];
    assert_eq!(
        apply(&effect(OutlinePlacement::Both), 3, 1, &subthreshold),
        subthreshold
    );
}

#[test]
fn identities_preserve_source_bits_and_do_not_write_the_snapshot() {
    let source = [[-0., f32::from_bits(1), 0., 1.], [0.125, 0.25, 0.5, 1.]];
    for effect in [
        Effect::PixelGrid {
            cell_px: [1, 1],
            origin_px: [i32::MIN, i32::MAX],
            edge: SampleEdge::Transparent,
        },
        outline(0, OutlinePlacement::Both),
        Effect::AlphaOutline {
            radius_px: 32,
            threshold: 0.5,
            color: [1., 0., 0., 0.],
            placement: OutlinePlacement::Both,
        },
    ] {
        let mut layer = source;
        let mut snapshot = [[0.75; 4]; 2];
        assert!(apply_pixel_effect(&effect, None, 2, 1, &mut layer, &mut snapshot).unwrap());
        assert_eq!(
            layer.map(|pixel| pixel.map(f32::to_bits)),
            source.map(|pixel| pixel.map(f32::to_bits))
        );
        assert_eq!(snapshot, [[0.75; 4]; 2]);
    }
}

#[test]
fn spatial_grid_and_outline_order_are_observable_and_read_immutable_neighbors() {
    let source = point_source(3, 3, [1, 1]);
    let grid = Effect::PixelGrid {
        cell_px: [2, 2],
        origin_px: [0, 0],
        edge: SampleEdge::Transparent,
    };
    let border = outline(1, OutlinePlacement::Outside);
    let grid_then_outline = apply(&border, 3, 3, &apply(&grid, 3, 3, &source));
    let outline_then_grid = apply(&grid, 3, 3, &apply(&border, 3, 3, &source));
    let block = [[0, 0], [1, 0], [0, 1], [1, 1]];
    assert_colors(
        &grid_then_outline,
        3,
        &block,
        &[[2, 0], [2, 1], [0, 2], [1, 2]],
    );
    assert_colors(&outline_then_grid, 3, &block, &[]);
    assert_ne!(grid_then_outline, outline_then_grid);
}

fn masked_outline_scene(isolate_masked_source: bool) -> Scene {
    let shape = json!({"id":"cutout","content":{"type":"rect","width":3,"height":3},
        "color":[0,0,1,1],"transform":{"x":2,"y":2},
        "mask":{"content":{"type":"rect","width":1,"height":5},"transform":{"x":3,"y":1}}});
    let border = json!({"type":"alpha_outline","radius_px":1,"threshold":0.5,"color":[1,0,0,1],"placement":"outside"});
    let mut value = json!({"schema_version":12,"name":"outline order oracle","width":7,"height":7,
        "fps":{"numerator":60,"denominator":1},"duration_frames":1,"background":[0,0,0,0],"fonts":[],"layers":[]});
    if isolate_masked_source {
        value["compositions"] = json!([{"id":"isolated","width":7,"height":7,"duration_frames":1,
            "background":[0,0,0,0],"layers":[shape]}]);
        value["layers"] = json!([{"id":"outlined","content":{"type":"composition","composition":"isolated"},
            "color":[1,1,1,1],"transform":{"opacity":0.5},"effects":[border]}]);
    } else {
        let mut direct = shape;
        direct["transform"]["opacity"] = json!(0.5);
        direct["effects"] = json!([border]);
        value["layers"] = json!([direct]);
    }
    serde_json::from_value(value).unwrap()
}

#[test]
fn rendered_outline_is_masked_then_receives_whole_layer_opacity_once() {
    let direct = masked_outline_scene(false);
    let isolated = masked_outline_scene(true);
    let render = |scene: &Scene| {
        Renderer::new_with_inputs(scene, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(scene, 0)
            .unwrap()
    };
    let direct_frame = render(&direct);
    let isolated_frame = render(&isolated);
    let blue = [[3, 2], [3, 3], [3, 4]];
    let direct_red = [[3, 1], [3, 5]];
    let isolated_red = [
        [3, 1],
        [3, 5],
        [2, 2],
        [4, 2],
        [2, 3],
        [4, 3],
        [2, 4],
        [4, 4],
    ];
    for (frame, red) in [
        (&direct_frame, direct_red.as_slice()),
        (&isolated_frame, isolated_red.as_slice()),
    ] {
        for (index, pixel) in frame.rgba.chunks_exact(4).enumerate() {
            let point = [index as u32 % 7, index as u32 / 7];
            let expected = if blue.contains(&point) {
                [0, 0, 255, 128]
            } else if red.contains(&point) {
                [255, 0, 0, 128]
            } else {
                [0; 4]
            };
            assert_eq!(pixel, expected, "pixel {point:?}");
        }
    }
    assert_ne!(direct_frame, isolated_frame);
}

#[test]
fn vector_origin_clock_does_not_replace_the_layer_clock_of_palette_effects() {
    let mut value = json!({"schema_version":12,"name":"vector effect clock oracle","width":8,"height":8,
        "fps":{"numerator":60,"denominator":1},"duration_frames":20,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"delayed-vector","start_frame":5,"color":[1,0,0,1],
            "content":{"type":"vector","shape":{"source":{"type":"inline","path":{"fill_rule":"non_zero","commands":[
                {"type":"move","to":[1,1]},{"type":"line","to":[5,1]},
                {"type":"line","to":[5,5]},{"type":"line","to":[1,5]},{"type":"close"}]}}}},
            "effects":[{"type":"palette_quantize","palette":{"colors":[[255,0,0,255],[0,255,0,255],[0,0,255,255]],
                "cycle":{"start":0,"length":3,"rate_hz":{"numerator":12,"denominator":1},"clock":"layer"}}}]}]});
    for (mapped, cases) in [
        (false, [(5, [0, 255, 0, 255]), (10, [0, 0, 255, 255])]),
        (true, [(5, [255, 0, 0, 255]), (10, [0, 255, 0, 255])]),
    ] {
        if mapped {
            value["layers"][0]["timeline"] = json!({"stages":[{"mapping":{"start_frame":5,
                "delay_frames":0,"stagger_frames":0,"duration_frames":15,"iterations":1,"direction":"normal"},"stagger_index":0}]});
        }
        let scene: Scene = serde_json::from_value(value.clone()).unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        for (frame, expected) in cases {
            let output = renderer.render(&scene, frame).unwrap();
            let index = ((2 * output.width + 2) * 4) as usize;
            // Without a timeline the effect uses owner frame5 while vector geometry starts at0.
            // An explicit timeline instead maps that same owner frame to layer-local0 for both.
            assert_eq!(
                &output.rgba[index..index + 4],
                expected,
                "mapped={mapped} frame={frame}"
            );
        }
    }
}

fn tiny_indexed_png(colors: [u8; 6]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        // The original two-color fixture declares indices directly; no rendered frame is encoded here.
        let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(colors.to_vec());
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[0, 1, 1, 0])
            .unwrap();
    }
    bytes
}

#[test]
fn immutable_index_snapshots_are_shared_and_dormant_bindings_revalidate_on_reused_renderers() {
    use std::sync::Arc;

    let value = json!({"schema_version":12,"name":"immutable indexed admission oracle","width":8,"height":8,
        "fps":{"numerator":60,"denominator":1},"duration_frames":20,"background":[0,0,0,0],"fonts":[],
        "assets":[{"id":"active","kind":"png","path":"active.png"},{"id":"dormant","kind":"png","path":"dormant.png"}],
        "layers":[
            {"id":"visible","content":{"type":"indexed_image","asset":"active","width":2,"height":2},"color":[1,1,1,1]},
            {"id":"later","start_frame":10,"content":{"type":"indexed_image","asset":"dormant","width":2,"height":2,
                "palette":{"type":"override","palette":{"colors":[[0,0,255,255],[255,255,0,255]]}}},"color":[1,1,1,1]}],
        "compositions":[{"id":"unused-library","width":2,"height":2,"duration_frames":20,"background":[0,0,0,0],
            "layers":[{"id":"library-image","content":{"type":"indexed_image","asset":"dormant","width":2,"height":2},"color":[1,1,1,1]}]}]});
    let mut scene: Scene = serde_json::from_value(value).unwrap();
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert(
        "active".into(),
        Arc::from(tiny_indexed_png([255, 0, 0, 0, 255, 0])),
    );
    inputs.asset_bytes.insert(
        "dormant".into(),
        Arc::from(tiny_indexed_png([0, 0, 255, 255, 255, 0])),
    );
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
    let key = crate::scoped_layer_key("root", "visible");
    let initial = renderer.prepare_frame(&scene, 0).unwrap();
    let active = Arc::clone(initial.raster(0, &key).unwrap().indexed.as_ref().unwrap());
    let dormant = renderer
        .asset_cache
        .get_indexed("dormant", &renderer.inputs)
        .unwrap();
    let rendered = renderer.render_prepared(&scene, &initial).unwrap();
    assert_eq!(&rendered.rgba[..4], [255, 0, 0, 255]);
    drop(initial);
    for frame in [5, 0, 3, 1] {
        let prepared = renderer.prepare_frame(&scene, frame).unwrap();
        let indexed = prepared.raster(0, &key).unwrap().indexed.as_ref().unwrap();
        assert!(Arc::ptr_eq(&active, indexed));
        assert!(Arc::ptr_eq(
            &dormant,
            &renderer
                .asset_cache
                .get_indexed("dormant", &renderer.inputs)
                .unwrap()
        ));
    }
    // max_index=1 is retained even though this binding is inactive at requested frame 0.
    let rve_scene::Content::IndexedImage { palette, .. } = &mut scene.layers[1].content else {
        unreachable!()
    };
    *palette = rve_scene::IndexedPalette::Override {
        palette: rve_scene::Palette {
            colors: vec![[0, 0, 255, 255]],
            cycle: None,
        },
    };
    scene.validate().unwrap();
    assert!(renderer.prepare_frame(&scene, 0).is_err());
    scene.layers[1].content = serde_json::from_value(
        json!({"type":"indexed_image","asset":"dormant","width":2,"height":2}),
    )
    .unwrap();
    let rve_scene::Content::IndexedImage { palette, .. } =
        &mut scene.compositions[0].layers[0].content
    else {
        unreachable!()
    };
    *palette = rve_scene::IndexedPalette::Embedded {
        cycle: Some(rve_scene::PaletteCycle {
            start: 0,
            length: 3,
            rate_hz: rve_scene::FrameRate::new(12, 1).unwrap(),
            phase_offset: 0,
            direction: rve_scene::CycleDirection::Forward,
            clock: rve_scene::EffectClock::Owner,
        }),
    };
    // The unused library has a structurally valid cycle that exceeds its two-entry PNG palette.
    scene.validate().unwrap();
    assert!(renderer.prepare_frame(&scene, 0).is_err());
    assert_eq!(active.indices, [0, 1, 1, 0]);
    assert_eq!(dormant.max_index, 1);
}
