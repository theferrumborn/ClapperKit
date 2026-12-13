//! Feature-gated CPU compositing of a decoded Scene24 clip against libdav1d reference planes.
#![cfg(feature = "clip-decode")]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rve_media::clip_color::{
    ChromaPolicy, ChromaSiting, ColorDescription, ColorLimits, Matrix, Plane, Primaries, Range,
    Transfer, Yuv420, yuv420_to_srgb_rgba,
};
use rve_project::{FrameCache, Project, ProjectError};
use rve_render::{Backend, Renderer};
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn evidence_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures")
        .join(relative)
}

fn clip_scene() -> Value {
    json!({
        "schema_version": 24,
        "name": "clip-cpu",
        "width": 320,
        "height": 180,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 90,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": 320.0,
                "height": 180.0,
                "source_fps": {"numerator": 30000, "denominator": 1001},
                "source_start_frame": 0,
                "source_frames": 150
            },
            "color": [1.0, 1.0, 1.0, 1.0]
        }]
    })
}

fn open_document_from(
    document: &Value,
    source: &std::path::Path,
) -> Result<(Project, PathBuf), ProjectError> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "scene24-clip-cpu-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("clips")).unwrap();
    fs::copy(source, root.join("clips/a.mp4")).unwrap();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(document).unwrap(),
    )
    .unwrap();
    let project = Project::open(&root.join("scene.json"))?;
    Ok((project, root))
}

fn open_document(document: &Value) -> Result<(Project, PathBuf), ProjectError> {
    open_document_from(
        document,
        &evidence_path("skill-audio-current-v1/project-sync/video.mp4"),
    )
}

fn open_project() -> (Project, PathBuf) {
    open_document(&clip_scene()).unwrap()
}

fn reference_rgba(frame_index: usize) -> Vec<u8> {
    let raw = fs::read(evidence_path("clip-import-reference-v1/reference.yuv")).unwrap();
    let width = 320_usize;
    let height = 180_usize;
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let luma = width * height;
    let chroma = chroma_width * chroma_height;
    let frame_bytes = luma + 2 * chroma;
    let start = frame_index * frame_bytes;
    let y = &raw[start..start + luma];
    let u = &raw[start + luma..start + luma + chroma];
    let v = &raw[start + luma + chroma..start + frame_bytes];
    let yuv = Yuv420 {
        width: width as u32,
        height: height as u32,
        y: Plane {
            data: y,
            stride: width,
        },
        u: Plane {
            data: u,
            stride: chroma_width,
        },
        v: Plane {
            data: v,
            stride: chroma_width,
        },
        color: ColorDescription {
            primaries: Primaries::Bt709,
            transfer: Transfer::Bt709,
            matrix: Matrix::Bt709,
            range: Range::Limited,
            chroma_siting: ChromaSiting::Centered,
        },
    };
    let pixels = (width * height) as u64;
    yuv420_to_srgb_rgba(
        &yuv,
        ChromaPolicy::RequireCentered,
        ColorLimits {
            max_pixels: pixels,
            max_output_bytes: pixels * 4,
            max_input_span_bytes: (luma + 2 * chroma) as u64,
        },
    )
    .unwrap()
}

fn rotate_ccw_rgba(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let out_width = height;
    let out_height = width;
    let mut out = vec![0u8; rgba.len()];
    for out_y in 0..out_height {
        for out_x in 0..out_width {
            let src_x = width - 1 - out_y;
            let src_y = out_x;
            let src = (src_y * width + src_x) * 4;
            let dst = (out_y * out_width + out_x) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    out
}

fn flip_horizontal_rgba(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; rgba.len()];
    for y in 0..height {
        for x in 0..width {
            let src = (y * width + x) * 4;
            let dst = (y * width + (width - 1 - x)) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    out
}

fn assert_close_tolerance(
    actual: &[u8],
    expected: &[u8],
    label: &str,
    max_allowed: u8,
    mean_allowed: f64,
) {
    assert_eq!(actual.len(), expected.len(), "{label}: byte length");
    let mut max = 0_u8;
    let mut sum = 0_u64;
    for (a, e) in actual.iter().zip(expected) {
        let diff = a.abs_diff(*e);
        max = max.max(diff);
        sum += u64::from(diff);
    }
    let mean = sum as f64 / actual.len() as f64;
    eprintln!("{label}: max channel diff {max}, mean diff {mean:.4}");
    assert!(
        max <= max_allowed && mean <= mean_allowed,
        "{label}: max diff {max}, mean diff {mean}"
    );
}

fn assert_close(actual: &[u8], expected: &[u8], label: &str) {
    assert_eq!(actual.len(), expected.len(), "{label}: byte length");
    let mut max = 0_u8;
    let mut sum = 0_u64;
    for (a, e) in actual.iter().zip(expected) {
        let diff = a.abs_diff(*e);
        max = max.max(diff);
        sum += u64::from(diff);
    }
    let mean = sum as f64 / actual.len() as f64;
    eprintln!("{label}: max channel diff {max}, mean diff {mean:.4}");
    assert!(
        max <= 2 && mean <= 0.5,
        "{label}: max diff {max}, mean diff {mean}"
    );
}

#[test]
fn cpu_render_matches_independent_reference_for_mapped_source_frames() {
    let (project, root) = open_project();
    assert_eq!(project.scene.schema_version, 24);
    let captured_provider = project.render_inputs.clip_provider("clip");
    let expected_source_identity = captured_provider
        .expect("clip provider captured")
        .identity();
    assert_ne!(expected_source_identity, blake3::hash(b"missing"));

    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    // Scene frame 38 at 30 fps maps to floor(38 * 30000 / (30 * 1001)) = 37.
    for (scene_frame, source_frame) in [(0_usize, 0_usize), (38, 37)] {
        let image = renderer
            .render(&project.scene, scene_frame as u64)
            .expect("CPU clip compositing");
        assert_eq!((image.width, image.height), (320, 180));
        let expected = reference_rgba(source_frame);
        assert_close(&image.rgba, &expected, &format!("scene {scene_frame}"));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn fractional_exposure_selects_source_frames_after_rate_conversion() {
    let mut scene = clip_scene();
    scene["fps"] = json!({"numerator":15,"denominator":1});
    scene["output"] = json!({"temporal":{"type":"motion_blur","samples":2,
        "shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
    let (project, _root) = open_document(&scene).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, 1).unwrap();
    assert_eq!(
        prepared.samples(),
        &[
            rve_scene::FrameSample::new(0, 3, 4).unwrap(),
            rve_scene::FrameSample::new(1, 1, 4).unwrap()
        ]
    );
    let provider = project.render_inputs.clip_provider("clip").unwrap();
    let scale = std::num::NonZeroU32::new(30000).unwrap();
    // At 15 fps the two exposure times map to source indices 1 and 2, not 0 and 1.
    let mut expected = [1001, 2002]
        .into_iter()
        .map(|pts| {
            provider
                .frame_at(pts, scale)
                .unwrap()
                .unwrap()
                .identity()
                .to_hex()
                .to_string()
        })
        .collect::<Vec<_>>();
    let mut actual = prepared
        .clip_identities()
        .into_iter()
        .map(|(_, hash)| hash.to_hex().to_string())
        .collect::<Vec<_>>();
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);

    // The layer timeline must receive the fractional input before a reverse mapping.
    scene["layers"][0]["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,
        "delay_frames":0,"stagger_frames":0,"duration_frames":40,"iterations":1,"direction":"reverse"},"stagger_index":0}]});
    let (reversed, _root) = open_document(&scene).unwrap();
    let mut renderer = Renderer::new_with_inputs(
        &reversed.scene,
        reversed.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    let prepared = renderer.prepare_frame(&reversed.scene, 1).unwrap();
    let provider = reversed.render_inputs.clip_provider("clip").unwrap();
    let mut expected = [75_i64 * 1001, 76_i64 * 1001]
        .into_iter()
        .map(|pts| {
            provider
                .frame_at(pts, scale)
                .unwrap()
                .unwrap()
                .identity()
                .to_hex()
                .to_string()
        })
        .collect::<Vec<_>>();
    let mut actual = prepared
        .clip_identities()
        .into_iter()
        .map(|(_, hash)| hash.to_hex().to_string())
        .collect::<Vec<_>>();
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected);
}

#[test]
fn scene25_clip_rate_uses_independent_exact_clock() {
    let mut scene = clip_scene();
    scene["schema_version"] = json!(25);
    scene["layers"][0]["start_frame"] = json!(5);
    scene["layers"][0]["clip_clock"] = json!({"numerator":1,"denominator":2});
    scene["layers"][0]["content"]["source_start_frame"] = json!(10);
    scene["layers"][0]["content"]["source_frames"] = json!(40);
    scene["layers"][0]["animations"] = json!([{"property":"x","keyframes":[
      {"frame":0,"value":0,"easing":{"type":"linear"}},
      {"frame":10,"value":10,"easing":{"type":"linear"}}]}]);
    let (project, _root) = open_document(&scene).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let provider = project.render_inputs.clip_provider("clip").unwrap();
    let scale = std::num::NonZeroU32::new(30000).unwrap();
    // floor((scene_frame - 5) / 2 * 1000/1001) + 10, separately from the owner's x track.
    for (frame, index) in [(5, 10), (6, 10), (7, 10), (8, 11), (15, 14)] {
        let expected = provider
            .frame_at(index * 1001, scale)
            .unwrap()
            .unwrap()
            .identity();
        let prepared = renderer.prepare_frame(&project.scene, frame).unwrap();
        assert_eq!(
            prepared.clip_identities()[0].1,
            expected,
            "scene frame {frame}"
        );
    }
    assert_eq!(project.scene.layers[0].evaluated_transform(5).x, 5.0);

    scene["layers"][0]["clip_clock"] = json!({"numerator":2,"denominator":1});
    let (fast, _root) = open_document(&scene).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&fast.scene, fast.render_inputs.clone(), Backend::Cpu).unwrap();
    let provider = fast.render_inputs.clip_provider("clip").unwrap();
    for (frame, index) in [(5, 10), (6, 11), (7, 13), (15, 29)] {
        let expected = provider
            .frame_at(index * 1001, scale)
            .unwrap()
            .unwrap()
            .identity();
        let prepared = renderer.prepare_frame(&fast.scene, frame).unwrap();
        assert_eq!(
            prepared.clip_identities()[0].1,
            expected,
            "double speed scene frame {frame}"
        );
    }
    scene["output"] = json!({"temporal":{"type":"motion_blur","samples":2,
        "shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
    let (exposed, _root) = open_document(&scene).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&exposed.scene, exposed.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&exposed.scene, 6).unwrap();
    let provider = exposed.render_inputs.clip_provider("clip").unwrap();
    let mut actual = prepared
        .clip_identities()
        .into_iter()
        .map(|(_, hash)| hash.to_hex().to_string())
        .collect::<Vec<_>>();
    let mut expected = [11_i64, 12_i64]
        .into_iter()
        .map(|index| {
            provider
                .frame_at(index * 1001, scale)
                .unwrap()
                .unwrap()
                .identity()
                .to_hex()
                .to_string()
        })
        .collect::<Vec<_>>();
    actual.sort();
    expected.sort();
    assert_eq!(
        actual, expected,
        "fractional shutter samples retain exact rate"
    );

    // An owner timeline changes the transform clock while the source clock remains independent.
    scene.as_object_mut().unwrap().remove("output");
    scene["layers"][0]["clip_clock"] = json!({"numerator":1,"denominator":2});
    scene["layers"][0]["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"delay_frames":0,
        "stagger_frames":0,"duration_frames":40,"iterations":1,"direction":"reverse"},"stagger_index":0}]});
    let (timed, _root) = open_document(&scene).unwrap();
    let provider = timed.render_inputs.clip_provider("clip").unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&timed.scene, timed.render_inputs.clone(), Backend::Cpu).unwrap();
    for (frame, index) in [(5, 10), (8, 11)] {
        let expected = provider
            .frame_at(index * 1001, scale)
            .unwrap()
            .unwrap()
            .identity();
        assert_eq!(
            renderer
                .prepare_frame(&timed.scene, frame)
                .unwrap()
                .clip_identities()[0]
                .1,
            expected
        );
    }
    assert_eq!(timed.scene.layers[0].evaluated_transform(5).x, 10.0);

    // Nested clips subtract their own start from their owning composition's clock.
    scene["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("timeline");
    scene["layers"][0]["start_frame"] = json!(3);
    scene["layers"][0]["end_frame"] = json!(25);
    let child = scene["layers"][0].clone();
    scene["compositions"] = json!([{ "id":"nested", "width":320,"height":180,"duration_frames":40,
        "background":[0,0,0,0],"layers":[child]}]);
    scene["layers"] = json!([{ "id":"parent","start_frame":2,"end_frame":40,"color":[1,1,1,1],
        "content":{"type":"composition","composition":"nested"}}]);
    let (nested, _root) = open_document(&scene).unwrap();
    let provider = nested.render_inputs.clip_provider("clip").unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&nested.scene, nested.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    for (frame, index) in [(5, 10), (8, 11)] {
        let expected = provider
            .frame_at(index * 1001, scale)
            .unwrap()
            .unwrap()
            .identity();
        assert_eq!(
            renderer
                .prepare_frame(&nested.scene, frame)
                .unwrap()
                .clip_identities()[0]
                .1,
            expected
        );
    }
}

#[test]
fn declared_source_range_and_rate_are_validated_against_decoded_frames() {
    let mut too_long = clip_scene();
    too_long["layers"][0]["content"]["source_frames"] = json!(151);
    let error = open_document(&too_long).unwrap_err();
    assert!(
        error.to_string().contains("stream has 150 samples"),
        "{error}"
    );

    let mut wrong_rate = clip_scene();
    wrong_rate["layers"][0]["content"]["source_fps"] =
        json!({"numerator": 30000, "denominator": 1000});
    let error = open_document(&wrong_rate).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("declared source_fps differs from the stream frame rate"),
        "{error}"
    );

    // A declared trim start selects the same decoded source index without seek.
    let mut trimmed = clip_scene();
    trimmed["layers"][0]["content"]["source_start_frame"] = json!(10);
    trimmed["layers"][0]["content"]["source_frames"] = json!(20);
    let (project, root) = open_document(&trimmed).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let image = renderer.render(&project.scene, 0).unwrap();
    assert_close(&image.rgba, &reference_rgba(10), "trimmed source frame 10");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn frame_cache_keys_and_hits_bind_the_captured_clip_snapshots() {
    let (project, root) = open_project();
    let cache = FrameCache::new(&project.root, 512 * 1024 * 1024).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, 38).unwrap();
    let key = cache
        .key_with_prepared(&project, &prepared, "cpu-clip-v1")
        .unwrap();
    let image = renderer.render_prepared(&project.scene, &prepared).unwrap();
    drop(prepared);
    cache.store(&key, &image).unwrap();
    let loaded = cache.load(&key, 320, 180).unwrap().unwrap();
    assert_eq!(loaded.rgba, image.rgba);
    drop(renderer);
    drop(project);

    // Reopening the same bytes and scene must reproduce the key and hit the same payload.
    let reopened = Project::open(&root.join("scene.json")).unwrap();
    let mut renderer = Renderer::new_with_inputs(
        &reopened.scene,
        reopened.render_inputs.clone(),
        Backend::Cpu,
    )
    .unwrap();
    let prepared = renderer.prepare_frame(&reopened.scene, 38).unwrap();
    let reopened_key = cache
        .key_with_prepared(&reopened, &prepared, "cpu-clip-v1")
        .unwrap();
    assert_eq!(key, reopened_key);
    assert_eq!(
        cache.load(&reopened_key, 320, 180).unwrap().unwrap().rgba,
        image.rgba
    );
    // A different exposure sample has different captured frame identity.
    let prepared_frame_zero = renderer.prepare_frame(&reopened.scene, 0).unwrap();
    let frame_zero_key = cache
        .key_with_prepared(&reopened, &prepared_frame_zero, "cpu-clip-v1")
        .unwrap();
    assert_ne!(key, frame_zero_key);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn out_of_order_scene_frames_use_seek_and_match_reference() {
    let (project, root) = open_project();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    // Scene 38 -> source 37, scene 81 -> source 80, scene 20 -> source 19.
    for (scene_frame, source_frame) in [(38_usize, 37_usize), (81, 80), (20, 19)] {
        let image = renderer.render(&project.scene, scene_frame as u64).unwrap();
        assert_close(
            &image.rgba,
            &reference_rgba(source_frame),
            &format!("random-access scene {scene_frame}"),
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn embedded_clip_audio_is_rejected_with_the_wav_route_message() {
    let error = open_document_from(
        &clip_scene(),
        &evidence_path("clip-audio-policy-v1/audio-track.mp4"),
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("embedded clip audio is not supported"),
        "{error}"
    );
    assert!(error.to_string().contains("separate WAV"), "{error}");
}

#[test]
fn hour_long_clip_renders_a_late_frame_deterministically() {
    let scene = json!({
        "schema_version": 24,
        "name": "hour-clip",
        "width": 64,
        "height": 64,
        "fps": {"numerator": 60, "denominator": 1},
        "duration_frames": 216_000,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": 64.0,
                "height": 64.0,
                "source_fps": {"numerator": 60, "denominator": 1},
                "source_start_frame": 0,
                "source_frames": 216_000
            },
            "color": [1.0, 1.0, 1.0, 1.0]
        }]
    });
    let (project, root) = open_document_from(&scene, &evidence_path("hour64-long.mp4")).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let first = renderer.render(&project.scene, 215_999).unwrap();
    let second = renderer.render(&project.scene, 215_999).unwrap();
    assert_eq!((first.width, first.height), (64, 64));
    assert_eq!(first.rgba, second.rgba);
    assert!(
        first.rgba.chunks_exact(4).any(|pixel| pixel[3] != 0),
        "late hour frame must not be empty"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn middle_trim_window_maps_to_the_expected_source_frames() {
    let mut trimmed = clip_scene();
    trimmed["layers"][0]["content"]["source_start_frame"] = json!(50);
    trimmed["layers"][0]["content"]["source_frames"] = json!(40);
    let (project, root) = open_document(&trimmed).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    for (scene_frame, source_frame) in [(0_usize, 50_usize), (38, 87)] {
        let image = renderer.render(&project.scene, scene_frame as u64).unwrap();
        assert_close(
            &image.rgba,
            &reference_rgba(source_frame),
            &format!("middle trim scene {scene_frame} -> source {source_frame}"),
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn vfr_and_nonzero_start_media_fail_closed_at_open() {
    let vfr_error = open_document_from(
        &clip_scene(),
        &evidence_path("clip-contract-fixtures-v1/vfr.mp4"),
    )
    .unwrap_err();
    assert!(
        vfr_error.to_string().contains("not constant-frame-rate"),
        "{vfr_error}"
    );

    let offset_error = open_document_from(
        &clip_scene(),
        &evidence_path("clip-contract-fixtures-v1/offset.mp4"),
    )
    .unwrap_err();
    assert!(
        offset_error.to_string().contains("edit-list"),
        "{offset_error}"
    );
}

#[test]
fn reversed_layer_timeline_retimes_clip_source_frames() {
    let mut timed = clip_scene();
    timed["layers"][0]["timeline"] = json!({
        "stages": [{
            "mapping": {
                "start_frame": 0,
                "delay_frames": 0,
                "stagger_frames": 0,
                "duration_frames": 40,
                "iterations": null,
                "direction": "reverse"
            },
            "stagger_index": 0
        }]
    });
    let (project, root) = open_document(&timed).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    // A 40-frame reversed stage maps scene 0..39 to local 39..0; the clip
    // content then maps local time through the scene fps to the source frame.
    // local 39 -> floor(39 * 1000 / 1001) = 38, local 38 -> 37, local 0 -> 0.
    for (scene_frame, source_frame) in [(0_usize, 38_usize), (1, 37), (39, 0)] {
        let image = renderer.render(&project.scene, scene_frame as u64).unwrap();
        assert_close(
            &image.rgba,
            &reference_rgba(source_frame),
            &format!("reversed scene {scene_frame} -> source {source_frame}"),
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unsupported_hdr_source_color_fails_closed_at_open() {
    let mut scene = clip_scene();
    scene["layers"][0]["content"]["source_frames"] = json!(30);
    let error = open_document_from(&scene, &evidence_path("clip-contract-fixtures-v1/hdr.mp4"))
        .unwrap_err();
    assert!(
        error.to_string().contains("source colour is not supported"),
        "{error}"
    );
}

#[test]
fn full_range_source_renders_close_to_an_independent_rust_reference() {
    let mut scene = clip_scene();
    scene["fps"] = json!({"numerator": 30000, "denominator": 1001});
    scene["layers"][0]["content"]["source_frames"] = json!(30);
    let (project, root) = open_document_from(
        &scene,
        &evidence_path("clip-contract-fixtures-v1/fullrange.mp4"),
    )
    .unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let image = renderer.render(&project.scene, 0).unwrap();
    // Compute the full-range oracle directly from visible YUV, independently
    // of the production converter and of external reference images.
    let path = evidence_path("clip-contract-fixtures-v1/fullrange.mp4");
    let mut cursor = rve_media::clip_cursor::ClipFrameCursor::new(
        fs::read(path).unwrap().into(),
        &Default::default(),
    )
    .unwrap();
    let f = cursor.next_frame(&mut || false).unwrap().unwrap();
    assert_eq!(f.color.range, Range::Full);
    let mut expected = Vec::new();
    for y in 0..180usize {
        for x in 0..320usize {
            let chroma = |plane: usize| {
                let mut value = 0.;
                for (i, wx) in [
                    (x / 2, 0.75),
                    (
                        ((x + 1) / 2)
                            .saturating_sub(usize::from(x % 2 == 0))
                            .min(159),
                        0.25,
                    ),
                ] {
                    for (j, wy) in [
                        (y / 2, 0.75),
                        (
                            ((y + 1) / 2)
                                .saturating_sub(usize::from(y % 2 == 0))
                                .min(89),
                            0.25,
                        ),
                    ] {
                        value += wx * wy * f64::from(f.planes[plane][j * 160 + i]);
                    }
                }
                (value - 128.) / 255.
            };
            let l = f64::from(f.planes[0][y * 320 + x]) / 255.;
            let r = l + 1.5748 * chroma(2);
            let b = l + 1.8556 * chroma(1);
            let g = (l - 0.2126 * r - 0.0722 * b) / 0.7152;
            for p in [r, g, b] {
                let linear = if p < 0.081 {
                    p / 4.5
                } else {
                    ((p + 0.099) / 1.099).powf(1. / 0.45)
                };
                let srgb = if linear <= 0.0031308 {
                    12.92 * linear
                } else {
                    1.055 * linear.powf(1. / 2.4) - 0.055
                };
                expected.push((srgb * 255.).round() as u8);
            }
            expected.push(255);
        }
    }
    assert_close_tolerance(&image.rgba, &expected, "full-range source frame 0", 8, 4.0);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rotated_source_paints_the_rotated_reference_frame() {
    let mut scene = clip_scene();
    scene["width"] = json!(180);
    scene["height"] = json!(320);
    scene["duration_frames"] = json!(90);
    scene["layers"][0]["content"]["width"] = json!(180.0);
    scene["layers"][0]["content"]["height"] = json!(320.0);
    let (project, root) = open_document_from(
        &scene,
        &evidence_path("clip-contract-fixtures-v1/rotated.mp4"),
    )
    .unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let image = renderer.render(&project.scene, 0).unwrap();
    assert_eq!((image.width, image.height), (180, 320));
    let expected = rotate_ccw_rgba(&reference_rgba(0), 320, 180);
    assert_close(&image.rgba, &expected, "rotated source frame 0");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mirrored_source_paints_the_flipped_reference_frame() {
    let (project, root) = open_document_from(
        &clip_scene(),
        &evidence_path("clip-contract-fixtures-v1/mirror.mp4"),
    )
    .unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let image = renderer.render(&project.scene, 0).unwrap();
    assert_eq!((image.width, image.height), (320, 180));
    let expected = flip_horizontal_rgba(&reference_rgba(0), 320, 180);
    assert_close(&image.rgba, &expected, "mirrored source frame 0");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ten_bit_source_paints_the_lossless_reference_frames() {
    let mut scene = clip_scene();
    scene["fps"] = json!({"numerator": 30000, "denominator": 1001});
    scene["layers"][0]["content"]["source_frames"] = json!(30);
    let (project, root) = open_document_from(
        &scene,
        &evidence_path("clip-contract-fixtures-v1/10bit.mp4"),
    )
    .unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let first = renderer.render(&project.scene, 0).unwrap();
    assert_eq!((first.width, first.height), (320, 180));
    assert_close(&first.rgba, &reference_rgba(0), "10-bit source frame 0");
    // SVT-AV1's CRF-0 10-bit encode preserves frame 0 exactly but later frames
    // carry at most one 10-bit sample step of encoder rounding; the converted
    // RGB path amplifies that slightly, so bound rather than require exactness.
    let late = renderer.render(&project.scene, 29).unwrap();
    assert_close_tolerance(
        &late.rgba,
        &reference_rgba(29),
        "10-bit source frame 29",
        6,
        0.1,
    );
    fs::remove_dir_all(root).unwrap();
}
