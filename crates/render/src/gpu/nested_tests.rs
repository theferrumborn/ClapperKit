use super::*;
use crate::{Backend, RendererInputs};
use serde_json::json;

#[test]
fn clip_snapshot_upload_replaces_same_size_asset_a_b_a() {
    use super::brush_gpu_tests::{parameters, read_float_target, test_float_targets};
    use std::{num::NonZeroU32, sync::Arc};
    let Ok(mut gpu) = GpuRenderer::new() else {
        eprintln!("SKIP: GPU adapter unavailable");
        return;
    };
    eprintln!("clip bridge adapter: {}", gpu.adapter_info);
    let scale = NonZeroU32::new(30).unwrap();
    let make =
        |pts, rgba| crate::ClipFrameSnapshot::new(1, 1, pts, scale, Arc::from(rgba), 4).unwrap();
    let a = make(0, [255, 0, 0, 128]);
    let b = make(0, [0, 255, 0, 128]);
    let a_other_time = make(1, [255, 0, 0, 128]);
    assert_ne!(a.identity(), b.identity());
    assert_ne!(a.identity(), a_other_time.identity());
    let images = [&a, &b, &a, &a_other_time].map(|snapshot| {
        crate::paint::linear_image_from_clip_snapshot("same", snapshot, 16).unwrap()
    });
    assert_ne!(images[0].key, images[1].key);
    assert_ne!(images[0].key, images[3].key);
    assert_ne!(
        images[0].key,
        AssetUploadKey::Static(AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: "same".into(),
            width: 1,
            height: 1
        })
    );
    test_float_targets(&mut gpu, [1, 1]);
    let mut params = parameters([1, 1]);
    params.u32(24, 1);
    params.u32(28, 1);
    params.f32(56, 1.0);
    params.f32(60, 1.0);
    params.u32(92, 1);
    let alpha = 128.0 / 255.0;
    for (image, expected) in images.iter().zip([
        [alpha, 0.0, 0.0, alpha],
        [0.0, alpha, 0.0, alpha],
        [alpha, 0.0, 0.0, alpha],
        [alpha, 0.0, 0.0, alpha],
    ]) {
        // Exercise the actual upload, paint dispatch, and GPU readback.
        gpu.upload_asset(image).unwrap();
        assert_eq!(gpu.asset_key.as_ref(), Some(&image.key));
        gpu.dispatch("paint", &params).unwrap();
        assert_eq!(read_float_target(&gpu, false)[0], expected);
    }
}

#[test]
fn static_linear_assets_stay_resident_in_multi_slot_lru_cache() {
    use super::brush_gpu_tests::{parameters, read_float_target, test_float_targets};
    let Ok(mut gpu) = GpuRenderer::new() else {
        eprintln!("SKIP: GPU adapter unavailable");
        return;
    };
    let make_static = |id: &str, rgba: [f32; 4]| LinearImage {
        key: AssetUploadKey::Static(AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: id.into(),
            width: 1,
            height: 1,
        }),
        width: 1,
        height: 1,
        pixels: vec![rgba],
        svg_surface_bytes: 0,
    };
    let img_a = make_static("svg-sky", [1.0, 0.25, 0.0, 1.0]);
    let img_b = make_static("svg-bridge", [0.0, 0.5, 1.0, 1.0]);
    test_float_targets(&mut gpu, [1, 1]);
    let mut params = parameters([1, 1]);
    params.u32(24, 1);
    params.u32(28, 1);
    params.f32(56, 1.0);
    params.f32(60, 1.0);
    params.u32(92, 1);
    // Alternating A -> B -> A -> B keeps both buffers resident without overwriting either slot.
    for (img, expected) in [
        (&img_a, [1.0, 0.25, 0.0, 1.0]),
        (&img_b, [0.0, 0.5, 1.0, 1.0]),
        (&img_a, [1.0, 0.25, 0.0, 1.0]),
        (&img_b, [0.0, 0.5, 1.0, 1.0]),
    ] {
        gpu.upload_asset(img).unwrap();
        gpu.dispatch("paint", &params).unwrap();
        assert_eq!(read_float_target(&gpu, false)[0], expected);
    }
    assert_eq!(gpu.static_assets.len(), 2);
    assert_eq!(gpu.static_asset_bytes, 32);
    let sky = Content::Svg {
        asset: "svg-sky".into(),
        width: 1.0,
        height: 1.0,
    };
    let zoom = Content::Svg {
        asset: "svg-sky".into(),
        width: 1.01,
        height: 1.0,
    };
    assert_eq!(gpu.resident_static_index(&zoom).unwrap(), None);
    let idx = gpu.resident_static_index(&sky).unwrap().unwrap();
    assert_eq!(gpu.bind_static(idx), (1, 1));
    gpu.dispatch("paint", &params).unwrap();
    assert_eq!(read_float_target(&gpu, false)[0], [1.0, 0.25, 0.0, 1.0]);
    let profile = gpu.profile_counters();
    assert_eq!(profile["static_asset_hits"], 3);
    assert_eq!(profile["static_asset_misses"], 2);
    assert_eq!(profile["linear_upload_bytes"], 32);
    gpu.release_preparation_uploads().unwrap();
    assert_eq!(gpu.profile_counters()["static_asset_evictions"], 2);
    assert_eq!(gpu.resident_static_index(&sky).unwrap(), None);
    assert!(gpu.static_assets.is_empty());
    assert_eq!(gpu.static_asset_bytes, 0);
}

#[test]
#[ignore = "full decoded-frame GPU upload and paint comparison"]
fn decoded_clip_snapshots_upload_in_nonmonotonic_order() {
    use super::brush_gpu_tests::{parameters, read_float_target, test_float_targets};
    use std::{num::NonZeroU32, sync::Arc};
    let Ok(mut gpu) = GpuRenderer::new() else {
        eprintln!("SKIP: GPU adapter unavailable");
        return;
    };
    eprintln!("decoded clip adapter: {}", gpu.adapter_info);
    let size = [320, 180];
    let frames: [&[u8]; 3] = [
        include_bytes!("../../tests/fixtures/clip-av1-reference/frame-0.rgba"),
        include_bytes!("../../tests/fixtures/clip-av1-reference/frame-37.rgba"),
        include_bytes!("../../tests/fixtures/clip-av1-reference/frame-149.rgba"),
    ];
    assert_ne!(frames[0], frames[1], "decoded fixture must change");
    assert_ne!(frames[0], frames[2], "decoded fixture must change");
    let timebase = NonZeroU32::new(30_000).unwrap();
    test_float_targets(&mut gpu, size);
    let mut params = parameters(size);
    params.u32(24, size[0]);
    params.u32(28, size[1]);
    params.f32(56, size[0] as f32);
    params.f32(60, size[1] as f32);
    params.u32(92, 1);
    // Exercise the same immutable upload slot in forward and backward order.
    for (index, pts) in [(0, 0), (1, 37_037), (2, 149_149), (0, 0)] {
        let snapshot = crate::ClipFrameSnapshot::new(
            size[0],
            size[1],
            pts,
            timebase,
            Arc::from(frames[index]),
            320 * 180 * 4,
        )
        .unwrap();
        let linear =
            crate::paint::linear_image_from_clip_snapshot("decoded", &snapshot, 320 * 180 * 16)
                .unwrap();
        gpu.upload_asset(&linear).unwrap();
        gpu.dispatch("paint", &params).unwrap();
        let actual = read_float_target(&gpu, false);
        assert_eq!(actual.len(), linear.pixels.len());
        let mut max_error = 0.0_f32;
        for (reference, observed) in linear.pixels.iter().zip(&actual) {
            for (a, b) in reference.iter().zip(observed) {
                assert!(b.is_finite());
                max_error = max_error.max((a - b).abs());
            }
        }
        eprintln!("decoded frame {index}: max linear channel error {max_error}");
        assert!(max_error <= 0.000_001, "decoded frame {index}: {max_error}");
    }
}

#[test]
fn native_composition_sampling_avoids_reciprocal_leak_and_keeps_image_path() {
    use super::brush_gpu_tests::{parameters, read_float_target, test_float_targets};
    let size = [64, 48];
    let mut gpu = GpuRenderer::new().unwrap();
    eprintln!("native sampling actual adapter: {}", gpu.adapter_info);
    test_float_targets(&mut gpu, size);
    let mut pixels = vec![[0.0; 4]; (size[0] * size[1]) as usize];
    for x in 37..40 {
        pixels[(13 * size[0] + x) as usize] = [0.3, 0.2, 0.1, 0.5];
    }
    gpu.upload_asset(&LinearImage {
        key: AssetUploadKey::Static(AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: "native-center-ab".into(),
            width: size[0],
            height: size[1],
        }),
        width: size[0],
        height: size[1],
        pixels: pixels.clone(),
        svg_surface_bytes: 0,
    })
    .unwrap();
    let mut params = parameters(size);
    params.u32(24, size[0]);
    params.u32(28, size[1]);
    params.f32(56, size[0] as f32);
    params.f32(60, size[1] as f32);
    params.u32(92, 1);
    gpu.dispatch("paint", &params).unwrap();
    let legacy_image = read_float_target(&gpu, false);
    params.u32(92, 4);
    gpu.dispatch("paint", &params).unwrap();
    let native_composition = read_float_target(&gpu, false);
    // The exact source buffer is the independent identity-copy oracle.
    assert_eq!(native_composition, pixels);
    let neighbor = (12 * size[0] + 37) as usize;
    eprintln!(
        "native center A/B row12: image={:?}, composition={:?}",
        legacy_image[neighbor], native_composition[neighbor]
    );
    assert_eq!(native_composition[neighbor], [0.0; 4]);
    // The image branch retains its existing reciprocal sample; repeat it after kind4
    // to verify no state or source-kind contamination changes that legacy output.
    params.u32(92, 1);
    gpu.dispatch("paint", &params).unwrap();
    assert_eq!(read_float_target(&gpu, false), legacy_image);
    // Non-native extents still use exactly the legacy general scaling expression.
    params.f32(56, 63.5);
    params.f32(60, 47.25);
    gpu.dispatch("paint", &params).unwrap();
    let scaled_image = read_float_target(&gpu, false);
    params.u32(92, 4);
    gpu.dispatch("paint", &params).unwrap();
    assert_eq!(read_float_target(&gpu, false), scaled_image);

    fn encoded_paint(gpu: &mut GpuRenderer, params: &Parameters, size: [u32; 2]) -> Frame {
        gpu.dispatch("clear", &Parameters::new(size[0], size[1]))
            .unwrap();
        gpu.dispatch("paint", params).unwrap();
        gpu.dispatch("composite", &parameters(size)).unwrap();
        gpu.dispatch("encode", &Parameters::new(size[0], size[1]))
            .unwrap();
        gpu.readback().unwrap()
    }
    params.f32(56, size[0] as f32);
    params.f32(60, size[1] as f32);
    params.u32(92, 1);
    let before = encoded_paint(&mut gpu, &params, size);
    params.u32(92, 4);
    let after = encoded_paint(&mut gpu, &params, size);
    params.u32(92, 1);
    assert_eq!(encoded_paint(&mut gpu, &params, size).rgba, before.rgba);
    eprintln!(
        "native sampling raw A/B hashes: image={}, composition={}",
        blake3::hash(&before.rgba),
        blake3::hash(&after.rgba)
    );
    // Captures are opt-in development evidence and never part of the production pipeline.
    if let Some(path) = std::env::var_os("RVE_NATIVE_SAMPLING_CAPTURE_DIR") {
        let path = std::path::PathBuf::from(path);
        assert!(path.is_absolute());
        std::fs::write(path.join("legacy-image.rgba"), &before.rgba).unwrap();
        std::fs::write(path.join("native-composition.rgba"), &after.rgba).unwrap();
    }
}

#[test]
fn nested_gpu_preserves_sub_byte_alpha_and_only_reads_back_the_root() {
    let scene: Scene = serde_json::from_value(json!({
        "schema_version":5,"name":"float child","width":2,"height":2,
        "fps":{"numerator":60,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0.0015],"fonts":[],
        "layers":[{"id":"instance","color":[1,1,1,1],
            "content":{"type":"composition","composition":"child"}}],
        "compositions":[{"id":"child","width":2,"height":2,
            "duration_frames":1,"background":[1,0,0,0.0015],"layers":[]}]
    }))
    .unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let frame = renderer.render(&scene, 0).unwrap();
    // Each alpha separately rounds to zero bytes; their linear composition must remain visible.
    assert_eq!(frame.rgba[3], 1);
    assert!((i16::from(frame.rgba[0]) - 188).abs() <= 1);
    assert_eq!(renderer.gpu.as_ref().unwrap().readback_count(), 1);
    let generation = renderer.gpu.as_ref().unwrap().resource_generation();
    renderer.render(&scene, 0).unwrap();
    assert_eq!(renderer.gpu.as_ref().unwrap().readback_count(), 2);
    assert_eq!(
        renderer.gpu.as_ref().unwrap().resource_generation(),
        generation
    );
}

#[test]
fn preparation_releases_obsolete_gpu_planes_even_when_asset_decode_fails() {
    let mut wire = json!({"schema_version":10,"name":"early target release","width":8,"height":8,
            "fps":{"numerator":30,"denominator":1},"duration_frames":3,"background":[0,0,0,1],"fonts":[],
            "assets":[{"id":"broken","path":"broken.svg","kind":"svg"}],"layers":[],
            "output":{"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1}}}});
    let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("broken".into(), std::sync::Arc::from(&b"invalid SVG"[..]));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let reference = renderer.render(&scene, 1).unwrap();
    assert!(renderer.gpu.as_ref().unwrap().temporal.is_some());
    // Preparation alone must discard disabled temporal storage without reallocating the root.
    wire["output"].as_object_mut().unwrap().remove("temporal");
    let still: Scene = serde_json::from_value(wire.clone()).unwrap();
    renderer.prepare_frame(&still, 1).unwrap();
    assert!(renderer.gpu.as_ref().unwrap().temporal.is_none());
    assert!(renderer.gpu.as_ref().unwrap().resources.is_some());
    wire["width"] = json!(10);
    wire["layers"] = json!([{"id":"broken","color":[1,1,1,1],"content":{"type":"svg","asset":"broken","width":8,"height":8}}]);
    let broken: Scene = serde_json::from_value(wire).unwrap();
    assert!(matches!(
        renderer.prepare_frame(&broken, 1),
        Err(RenderError::Asset(_))
    ));
    let gpu = renderer.gpu.as_ref().unwrap();
    assert!(gpu.resources.is_none());
    assert_eq!(gpu.live_target_bytes, 0);
    assert_eq!(renderer.render(&scene, 1).unwrap(), reference);
}

#[test]
fn png_preparation_pressure_releases_same_size_targets_and_upload_slots() {
    let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"GPU PNG preparation pressure","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"a","path":"a.png","kind":"png"},{"id":"b","path":"b.png","kind":"png"}],
            "layers":[{"id":"image","content":{"type":"image","asset":"a","width":16,"height":16},"color":[1,1,1,1]}]
        })).unwrap();
    let mut inputs = RendererInputs::default();
    let bytes: Arc<[u8]> =
        Arc::from(&include_bytes!("../../../../examples/collage-cutout/assets/cutout-a.png")[..]);
    inputs.asset_bytes.insert("a".into(), Arc::clone(&bytes));
    inputs.asset_bytes.insert("b".into(), bytes);
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let original = renderer.render(&scene, 0).unwrap();
    let before = renderer.preparation_backend_live_bytes().unwrap();
    let gpu = renderer.gpu.as_ref().unwrap();
    assert!(gpu.live_target_bytes > 0 && gpu.asset_capacity > 0);
    renderer
        .admit_png_preparation_with_limit(&scene.layers[0].content, 0)
        .unwrap();
    assert_eq!(renderer.preparation_backend_live_bytes().unwrap(), before);
    let cold = Content::Image {
        asset: "b".into(),
        width: 16.0,
        height: 16.0,
    };
    let fixed = renderer.retained_memory_allowance()
        + crate::prepared::MAX_PREPARED_BYTES
        + renderer
            .asset_cache
            .png_preparation_bytes(&cold, &renderer.inputs)
            .unwrap();
    let empty = PALETTE_BUFFER_BYTES
        + MAX_PENDING_SMALL_UPLOAD_BYTES
        + MAX_GLYPH_RESIDENCY_BYTES
        + 16
        + 4
        + 16;
    // The limit admits decoder/caches only after both the old root and its upload slot end.
    renderer
        .admit_png_preparation_with_limit(&cold, fixed + empty as usize)
        .unwrap();
    let gpu = renderer.gpu.as_ref().unwrap();
    assert!(gpu.resources.is_none());
    assert_eq!(gpu.live_target_bytes, 0);
    assert_eq!(gpu.asset_capacity, 16);
    assert!(gpu.asset_key.is_none());
    assert!(renderer.preparation_backend_live_bytes().unwrap() <= empty as usize);
    let mut next = scene.clone();
    next.layers[0].content = cold;
    // Ordinary rendering rebuilds released slots and produces the same decoded pixels.
    assert_eq!(renderer.render(&next, 0).unwrap(), original);
    assert!(renderer.gpu.as_ref().unwrap().asset_capacity > 0);
}

#[test]
fn gpu_residency_survives_host_eviction_and_falls_back_after_gpu_eviction() {
    let scene: Scene = serde_json::from_value(json!({
        "schema_version":2,"name":"GPU retained SVG","width":32,"height":32,
        "fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],
        "assets":[{"id":"a","path":"a.svg","kind":"svg"}],
        "layers":[{"id":"image","content":{"type":"svg","asset":"a","width":16,"height":16},"color":[1,1,1,1],"transform":{"x":0.5,"y":1.5}}]
    })).unwrap();
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("a".into(), Arc::from(&br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect x="3" y="5" width="8" height="6" fill="red"/></svg>"#[..]));
    let reference = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let original = renderer.render(&scene, 0).unwrap();
    // Half-pixel translation samples both sides of all four cropped edges.
    assert_eq!(original, reference);
    assert!(
        original
            .rgba
            .chunks_exact(4)
            .any(|px| px[3] > 0 && px[3] < 255)
    );
    renderer.asset_cache.evict_test_raster("a", 16, 16);
    let prepared = renderer.prepare_frame(&scene, 0).unwrap();
    assert!(prepared.runtime_raster_reserve(&renderer.asset_cache) > 0);
    assert_eq!(
        renderer.render_prepared(&scene, &prepared).unwrap(),
        original
    );
    let profile = renderer.gpu_profile_counters();
    assert_eq!(profile["host_raster_reuses"], 1);
    assert_eq!(profile["static_asset_hits"], 1);
    assert_eq!(profile["linear_upload_bytes"], 8 * 6 * 16);
    assert_eq!(profile["transparent_bytes_saved"], (16 * 16 - 8 * 6) * 16);
    // A retained plan may outlive both caches. The next draw must rebuild the same pixels.
    renderer
        .gpu
        .as_mut()
        .unwrap()
        .clear_static_assets()
        .unwrap();
    assert_eq!(
        renderer.render_prepared(&scene, &prepared).unwrap(),
        original
    );
    assert_eq!(renderer.gpu_profile_counters()["static_asset_misses"], 2);
}

#[test]
fn runtime_svg_preflight_releases_targets_before_evicted_rasterization() {
    let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"GPU runtime SVG pressure","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"a","path":"a.svg","kind":"svg"}],
            "layers":[{"id":"image","content":{"type":"svg","asset":"a","width":16,"height":16},"color":[1,1,1,1]}]
        })).unwrap();
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert("a".into(), Arc::from(&br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><g opacity="0.5"><rect width="16" height="16" fill="red"/></g></svg>"#[..]));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let original = renderer.render(&scene, 0).unwrap();
    let prepared = renderer.prepare_frame(&scene, 0).unwrap();
    let mut gpu = renderer.gpu.take().unwrap();
    gpu.preflight_prepared(&mut renderer, &scene, &prepared)
        .unwrap();
    let warm_budget = gpu.backend_reserved_bytes;
    renderer.asset_cache.evict_test_raster("a", 16, 16);
    let reserve = prepared.runtime_raster_reserve(&renderer.asset_cache);
    assert!(reserve > 16 * 16 * 4);
    let fixed = renderer.retained_memory_allowance() as u64
        + crate::prepared::MAX_PREPARED_BYTES as u64
        + reserve as u64;
    let empty = PALETTE_BUFFER_BYTES
        + MAX_PENDING_SMALL_UPLOAD_BYTES
        + MAX_GLYPH_RESIDENCY_BYTES
        + 16
        + 4
        + 16;
    // The evicted SVG's validated surface model is reserved before GPU preflight re-rasterizes it.
    gpu.admit_runtime_raster_preflight(&renderer, reserve, fixed + empty)
        .unwrap();
    assert!(gpu.resources.is_none());
    gpu.preflight_prepared(&mut renderer, &scene, &prepared)
        .unwrap();
    assert_eq!(gpu.backend_reserved_bytes, warm_budget + reserve as u64);
    renderer.gpu = Some(gpu);
    assert_eq!(
        renderer.render_prepared(&scene, &prepared).unwrap(),
        original
    );
}

#[test]
fn runtime_png_preflight_releases_targets_before_evicted_image_decode() {
    let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"GPU runtime PNG pressure","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"a","path":"a.png","kind":"png"}],
            "layers":[{"id":"image","content":{"type":"image","asset":"a","width":16,"height":16},"color":[1,1,1,1]}]
        })).unwrap();
    let mut inputs = RendererInputs::default();
    inputs.asset_bytes.insert(
        "a".into(),
        Arc::from(&include_bytes!("../../../../examples/collage-cutout/assets/cutout-a.png")[..]),
    );
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let original = renderer.render(&scene, 0).unwrap();
    let prepared = renderer.prepare_frame(&scene, 0).unwrap();
    let mut gpu = renderer.gpu.take().unwrap();
    gpu.preflight_prepared(&mut renderer, &scene, &prepared)
        .unwrap();
    let warm_budget = gpu.backend_reserved_bytes;
    renderer.asset_cache.evict_test_image("a");
    let reserve = prepared.runtime_raster_reserve(&renderer.asset_cache);
    assert!(reserve > 0);
    assert!(
        renderer
            .asset_cache
            .needs_png_decode(&scene.layers[0].content)
    );
    let fixed = renderer.retained_memory_allowance() as u64
        + crate::prepared::MAX_PREPARED_BYTES as u64
        + reserve as u64;
    let empty = PALETTE_BUFFER_BYTES
        + MAX_PENDING_SMALL_UPLOAD_BYTES
        + MAX_GLYPH_RESIDENCY_BYTES
        + 16
        + 4
        + 16;
    // Under pressure, end old target/upload lifetimes before the preflight can decode.
    gpu.admit_runtime_raster_preflight(&renderer, reserve, fixed + empty)
        .unwrap();
    assert!(gpu.resources.is_none());
    assert_eq!(gpu.asset_capacity, 16);
    gpu.preflight_prepared(&mut renderer, &scene, &prepared)
        .unwrap();
    assert!(
        !renderer
            .asset_cache
            .needs_png_decode(&scene.layers[0].content)
    );
    assert_eq!(gpu.backend_reserved_bytes, warm_budget + reserve as u64);
    renderer.gpu = Some(gpu);
    assert_eq!(
        renderer.render_prepared(&scene, &prepared).unwrap(),
        original
    );
}

#[test]
fn runtime_png_actual_cache_eviction_is_reserved_in_gpu_preflight_and_paint() {
    let (scene, inputs) = crate::tests::runtime_png_eviction_fixture();
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    let prepared = renderer.prepare_frame(&scene, 0).unwrap();
    let reserve = prepared.runtime_raster_reserve(&renderer.asset_cache);
    assert!(reserve >= rve_graphics::PngLimits::default().max_decoder_bytes);
    let before = renderer.asset_cache.eviction_generation();
    // The 17 distinct native images overflow the real 256 MiB pool twice: in
    // GPU preflight and again while painting, rather than through a mock miss.
    let frame = renderer.render_prepared(&scene, &prepared).unwrap();
    // Seventeen evictions in each pass demonstrate misses during both preflight and paint.
    assert!(renderer.asset_cache.eviction_generation() >= before + 34);
    let gpu = renderer.gpu.as_ref().unwrap();
    assert!(gpu.backend_reserved_bytes >= reserve as u64);
    let offset = (8 * 32 + 8) * 4;
    for (&actual, expected) in frame.rgba[offset..offset + 4]
        .iter()
        .zip([50_u8, 130, 220, 255])
    {
        assert!(actual.abs_diff(expected) <= 1);
    }
}

#[test]
fn nested_gpu_vector_children_use_vello_with_scoped_instances() {
    let scene: Scene = serde_json::from_value(json!({
        "schema_version":5,"name":"vector child","width":24,"height":16,
        "fps":{"numerator":60,"denominator":1},"duration_frames":1,
        "background":[0,0,0,0],"fonts":[],
        "layers":[
            {"id":"left","color":[1,1,1,1],"transform":{"x":1,"y":1},
                "content":{"type":"composition","composition":"child"}},
            {"id":"right","color":[0,1,0,1],"transform":{"x":13,"y":1},
                "content":{"type":"composition","composition":"child"}}
        ],
        "compositions":[{"id":"child","width":10,"height":12,
            "duration_frames":1,"background":[0,0,0,0],"layers":[
            {"id":"same_local_id","color":[1,1,1,1],"content":{"type":"vector","shape":{
                "source":{"type":"inline","path":{"commands":[
                    {"type":"move","to":[2,2]},{"type":"line","to":[8,2]},
                    {"type":"line","to":[8,10]},{"type":"line","to":[2,10]},
                    {"type":"close"}],"fill_rule":"non_zero"}}}}}
        ]}]
    }))
    .unwrap();
    let cpu = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
    let gpu = renderer.render(&scene, 0).unwrap();
    // Integer square boundaries give independent exact samples through two isolated Vello targets.
    assert_eq!(gpu.rgba, cpu.rgba);
    assert_eq!(
        &gpu.rgba[(5 * 24 + 5) * 4..(5 * 24 + 5) * 4 + 4],
        &[255, 255, 255, 255]
    );
    assert_eq!(
        &gpu.rgba[(5 * 24 + 17) * 4..(5 * 24 + 17) * 4 + 4],
        &[0, 255, 0, 255]
    );
    assert_eq!(renderer.gpu.as_ref().unwrap().readback_count(), 1);
}

#[test]
fn expired_gpu_composition_skips_its_invalid_png_mask_like_the_graph() {
    let scene: Scene = serde_json::from_value(json!({
        "schema_version":5,"name":"expired mask","width":2,"height":2,
        "fps":{"numerator":60,"denominator":1},"duration_frames":2,
        "background":[0,0,0,0],"fonts":[],
        "assets":[{"id":"broken","path":"broken.png","kind":"png"}],
        "layers":[{"id":"instance","color":[1,1,1,1],
            "content":{"type":"composition","composition":"child"},
            "mask":{"content":{"type":"image","asset":"broken","width":2,"height":2}}}],
        "compositions":[{"id":"child","width":2,"height":2,
            "duration_frames":1,"background":[1,0,0,1],"layers":[]}]
    }))
    .unwrap();
    let mut inputs = RendererInputs::default();
    inputs
        .asset_bytes
        .insert("broken".into(), Arc::from(b"invalid PNG".as_slice()));
    let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
    // The live frame proves this mask fails decoding; expiry must suppress that work entirely.
    assert!(matches!(
        renderer.render(&scene, 0),
        Err(RenderError::Asset(_))
    ));
    let graph = RenderGraph::for_frame_backend(&scene, 1, Backend::Gpu).unwrap();
    assert!(
        !graph
            .passes
            .iter()
            .any(|pass| pass.kind == crate::graph::PassKind::AssetDecode)
    );
    let frame = renderer.render(&scene, 1).unwrap();
    assert_eq!(frame.rgba, vec![0; 16]);
    assert_eq!(renderer.gpu.as_ref().unwrap().readback_count(), 1);
}

#[test]
fn nested_gpu_admission_includes_ancestor_targets_and_the_asset_slot() {
    let mut gpu = GpuRenderer::new().unwrap();
    gpu.ensure_resources(4, 4).unwrap();
    let child = gpu.create_resources(4, 4).unwrap();
    let child_bytes = child.owned_bytes;
    drop(child);
    // Simulate already admitted ancestors at the boundary without allocating a gigabyte in a test.
    gpu.live_target_bytes = MAX_OWNED_GPU_BYTES - gpu.asset_capacity - child_bytes + 1;
    assert!(matches!(
        gpu.create_resources(4, 4),
        Err(RenderError::ResourceLimit(_))
    ));
}
