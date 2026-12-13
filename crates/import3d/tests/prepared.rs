//! Captured-source identity, cache ownership and strict admission controls.
use rve_import3d::prepared::PreparedModelCache;
use rve_import3d::{ConvertLimits, GltfAnimationSelection, GltfImportOptions, ImportError};
use serde_json::json;
use std::sync::{Arc, Barrier};

fn triangle(tag: u32) -> Arc<[u8]> {
    // Original indexed triangle with explicit normals avoids approximation warnings.
    let mut bin = Vec::new();
    for value in [
        -1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
        1.0,
    ] {
        bin.extend(value.to_le_bytes());
    }
    for index in [0u16, 1, 2] {
        bin.extend(index.to_le_bytes());
    }
    let mut doc = json!({"asset":{"version":"2.0"},"extras":{"tag":tag},
        "scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1},"indices":2}]}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-1,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"},
            {"bufferView":2,"componentType":5123,"count":3,"type":"SCALAR"}],
        "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":36},
            {"buffer":0,"byteOffset":72,"byteLength":6}],"buffers":[{"byteLength":78}]});
    if tag == 99 {
        // This is deliberately not a PNG: inspection must reject images before conversion decodes them.
        doc["images"] = json!([{"bufferView":0,"mimeType":"image/png"}]);
    }
    let mut text = serde_json::to_vec(&doc).unwrap();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let mut out = b"glTF".to_vec();
    out.extend(2u32.to_le_bytes());
    out.extend(((28 + text.len() + bin.len()) as u32).to_le_bytes());
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    out.into()
}
fn options() -> GltfImportOptions {
    GltfImportOptions {
        animation: GltfAnimationSelection::Rest,
        ..Default::default()
    }
}

#[test]
fn captured_bytes_options_and_limits_define_identity() {
    let cache = PreparedModelCache::new(8, 16 * 1024 * 1024);
    let limits = ConvertLimits::default();
    let bytes = triangle(0);
    let mut options = options();
    let first = cache
        .prepare_static_embedded_glb(bytes.clone(), &limits, &options)
        .unwrap();
    assert!(!first.cache_hit);
    let second = cache
        .prepare_static_embedded_glb(bytes.clone(), &limits, &options)
        .unwrap();
    assert!(second.cache_hit);
    assert!(Arc::ptr_eq(&first.model, &second.model));
    assert_eq!(second.model.source.as_ref(), bytes.as_ref());
    assert_eq!(
        second.model.report.blake3,
        blake3::hash(&bytes).to_hex().to_string()
    );
    options.metallic_roughness_pbr = true;
    assert!(
        !cache
            .prepare_static_embedded_glb(bytes.clone(), &limits, &options)
            .unwrap()
            .cache_hit
    );
    options.fps.numerator = 60;
    assert!(
        !cache
            .prepare_static_embedded_glb(bytes.clone(), &limits, &options)
            .unwrap()
            .cache_hit
    );
    let mut tight = limits;
    tight.source.max_declared_vertices = 2;
    let count = cache.retained().unwrap().0;
    assert!(
        cache
            .prepare_static_embedded_glb(bytes.clone(), &tight, &options)
            .is_err()
    );
    assert_eq!(cache.retained().unwrap().0, count);
    assert!(
        !cache
            .prepare_static_embedded_glb(triangle(1), &limits, &options)
            .unwrap()
            .cache_hit
    );
}

#[test]
fn strict_eviction_and_uncached_ownership() {
    let limits = ConvertLimits::default();
    let options = options();
    let bytes = triangle(0);
    let cache = PreparedModelCache::new(1, 16 * 1024 * 1024);
    let a = cache
        .prepare_static_embedded_glb(bytes.clone(), &limits, &options)
        .unwrap();
    assert!(a.owned_bytes > bytes.len() as u64);
    cache
        .prepare_static_embedded_glb(triangle(1), &limits, &options)
        .unwrap();
    assert!(
        !cache
            .prepare_static_embedded_glb(bytes.clone(), &limits, &options)
            .unwrap()
            .cache_hit
    );
    assert_eq!(cache.retained().unwrap().0, 1);
    for (count, budget) in [(0, 16 * 1024 * 1024), (8, 1), (8, a.owned_bytes)] {
        let tiny = PreparedModelCache::new(count, budget);
        let result = tiny
            .prepare_static_embedded_glb(bytes.clone(), &limits, &options)
            .unwrap();
        // Oversize/disabled results have one owner and can be moved into GUI geometry.
        assert_eq!(Arc::strong_count(&result.model), 1);
        let owned = result.into_owned();
        assert_eq!(owned.source.as_ref(), bytes.as_ref());
        let (entries, retained) = tiny.retained().unwrap();
        assert_eq!(entries, 0);
        assert!(retained <= budget);
    }
    let failing = PreparedModelCache::new(2, 1024 * 1024);
    assert!(matches!(
        failing.prepare_static_embedded_glb(Arc::from(&b"broken"[..]), &limits, &options),
        Err(ImportError::Parse(_))
    ));
    assert_eq!(failing.retained().unwrap(), (0, 0));
}

#[test]
fn concurrent_identical_requests_share_one_success() {
    let cache = Arc::new(PreparedModelCache::new(2, 16 * 1024 * 1024));
    let bytes = triangle(0);
    let barrier = Arc::new(Barrier::new(4));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let cache = cache.clone();
            let bytes = bytes.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                cache
                    .prepare_static_embedded_glb(bytes, &ConvertLimits::default(), &options())
                    .unwrap()
            })
        })
        .collect();
    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| !r.cache_hit).count(), 1);
    assert!(
        results
            .iter()
            .all(|r| Arc::ptr_eq(&r.model, &results[0].model))
    );
    assert_eq!(cache.retained().unwrap().0, 1);
}

#[test]
fn unsupported_image_is_rejected_before_expansion_and_never_cached() {
    let cache = PreparedModelCache::new(2, 16 * 1024 * 1024);
    let result =
        cache.prepare_static_embedded_glb(triangle(99), &ConvertLimits::default(), &options());
    match result {
        Err(ImportError::Unsupported(message)) => assert!(message.contains("untextured")),
        _ => panic!("image-bearing GLB must fail the static input gate"),
    }
    assert_eq!(cache.retained().unwrap(), (0, 0));
}

#[test]
fn hits_do_not_refresh_fifo_eviction_order() {
    let cache = PreparedModelCache::new(2, 16 * 1024 * 1024);
    let limits = ConvertLimits::default();
    let options = options();
    cache
        .prepare_static_embedded_glb(triangle(0), &limits, &options)
        .unwrap();
    cache
        .prepare_static_embedded_glb(triangle(1), &limits, &options)
        .unwrap();
    assert!(
        cache
            .prepare_static_embedded_glb(triangle(0), &limits, &options)
            .unwrap()
            .cache_hit
    );
    cache
        .prepare_static_embedded_glb(triangle(2), &limits, &options)
        .unwrap();
    assert!(
        cache
            .prepare_static_embedded_glb(triangle(1), &limits, &options)
            .unwrap()
            .cache_hit
    );
    assert!(
        !cache
            .prepare_static_embedded_glb(triangle(0), &limits, &options)
            .unwrap()
            .cache_hit
    );
}

#[test]
fn byte_budget_evicts_even_when_entry_slots_remain() {
    let options = options();
    let limits = ConvertLimits::default();
    let probe = PreparedModelCache::new(2, 16 * 1024 * 1024);
    let first = probe
        .prepare_static_embedded_glb(triangle(0), &limits, &options)
        .unwrap();
    let budget = probe.retained().unwrap().1;
    assert!(budget > first.owned_bytes);
    // This budget holds one expanded model plus the two-slot table, never two models.
    let cache = PreparedModelCache::new(2, budget);
    cache
        .prepare_static_embedded_glb(triangle(0), &limits, &options)
        .unwrap();
    cache
        .prepare_static_embedded_glb(triangle(1), &limits, &options)
        .unwrap();
    assert_eq!(cache.retained().unwrap().0, 1);
    assert!(cache.retained().unwrap().1 <= budget);
    assert!(
        !cache
            .prepare_static_embedded_glb(triangle(0), &limits, &options)
            .unwrap()
            .cache_hit
    );
    assert!(cache.retained().unwrap().1 <= budget);
}

fn animated_quad_with_supported_sampler() -> Arc<[u8]> {
    // Preserve the original animated geometry while specifying the native sampler semantics.
    let source = include_bytes!("../../../fixtures/models/quad.glb");
    let length = u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
    let mut document: serde_json::Value = serde_json::from_slice(&source[20..20 + length]).unwrap();
    document["samplers"][0] =
        json!({"wrapS":33071,"wrapT":33071,"magFilter":9729,"minFilter":9729});
    let mut json = serde_json::to_vec(&document).unwrap();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let tail = &source[20 + length..];
    let mut glb = b"glTF".to_vec();
    glb.extend(2u32.to_le_bytes());
    glb.extend(((20 + json.len() + tail.len()) as u32).to_le_bytes());
    glb.extend((json.len() as u32).to_le_bytes());
    glb.extend(b"JSON");
    glb.extend(json);
    glb.extend(tail);
    glb.into()
}

#[test]
fn explicit_animated_sources_keep_texture_skin_and_cache_identity() {
    let cache = PreparedModelCache::new(5, 32 * 1024 * 1024);
    let limits = ConvertLimits::default();
    let mut options = GltfImportOptions {
        animation: GltfAnimationSelection::Index(0),
        max_frames: 4096,
        metallic_roughness_pbr: true,
        ..Default::default()
    };
    let quad = animated_quad_with_supported_sampler();
    let first = cache
        .prepare_animated_embedded_textured_glb(quad.clone(), &limits, &options)
        .unwrap();
    assert!(!first.cache_hit);
    assert_eq!(first.model.source.as_ref(), quad.as_ref());
    assert_eq!(
        first
            .model
            .conversion
            .animation
            .as_ref()
            .unwrap()
            .output_frames,
        31
    );
    assert_eq!(first.model.conversion.asset_files.len(), 1);
    assert_eq!(first.model.conversion.texture_materials.len(), 1);
    assert!(
        first
            .model
            .conversion
            .warnings
            .iter()
            .any(|w| w.contains("subframe interpolation"))
    );
    assert!(
        cache
            .prepare_animated_embedded_textured_glb(quad.clone(), &limits, &options)
            .unwrap()
            .cache_hit
    );
    // Selection policy belongs to the cache identity and cannot bypass static rejection.
    assert!(
        cache
            .prepare_static_embedded_textured_glb(quad.clone(), &limits, &options)
            .is_err()
    );
    options.fps = rve_scene::FrameRate {
        numerator: 30000,
        denominator: 1001,
    };
    let fractional = cache
        .prepare_animated_embedded_textured_glb(quad.clone(), &limits, &options)
        .unwrap();
    assert!(!fractional.cache_hit);
    assert_eq!(
        fractional.model.conversion.animation.as_ref().unwrap().fps,
        options.fps
    );
    options.max_frames = 2;
    assert!(
        cache
            .prepare_animated_embedded_textured_glb(quad.clone(), &limits, &options)
            .is_err()
    );
    options.max_frames = 4096;
    options.animation = GltfAnimationSelection::Index(99);
    assert!(
        cache
            .prepare_animated_embedded_textured_glb(quad.clone(), &limits, &options)
            .is_err()
    );
    options.animation = GltfAnimationSelection::First;
    assert!(
        cache
            .prepare_animated_embedded_textured_glb(quad, &limits, &options)
            .is_err()
    );

    // Two real skinned clips retain distinct sampled tracks and independent cache entries.
    let horse: Arc<[u8]> = Arc::from(
        &include_bytes!("../../../examples/horseback-3d/assets/quaternius-horse.glb")[..],
    );
    options.fps = rve_scene::FrameRate {
        numerator: 30,
        denominator: 1,
    };
    options.animation = GltfAnimationSelection::Index(0);
    let headbutt = cache
        .prepare_animated_embedded_textured_glb(horse.clone(), &limits, &options)
        .unwrap();
    assert!(headbutt.model.report.skins > 0);
    assert_eq!(
        headbutt.model.conversion.animation.as_ref().unwrap().index,
        0
    );
    assert!(
        headbutt
            .model
            .conversion
            .model
            .meshes
            .iter()
            .any(|mesh| matches!(
                mesh.source,
                rve_scene::scene3d::MeshSource3d::SkinnedIndexed { .. }
            ))
    );
    options.animation = GltfAnimationSelection::Index(1);
    let kick = cache
        .prepare_animated_embedded_textured_glb(horse.clone(), &limits, &options)
        .unwrap();
    assert!(!kick.cache_hit);
    assert_eq!(kick.model.conversion.animation.as_ref().unwrap().index, 1);
    assert_ne!(
        headbutt.model.conversion.animation.as_ref().unwrap().name,
        kick.model.conversion.animation.as_ref().unwrap().name
    );
    assert!(
        cache
            .prepare_animated_embedded_textured_glb(horse, &limits, &options)
            .unwrap()
            .cache_hit
    );
    assert!(cache.retained().unwrap().1 <= 32 * 1024 * 1024);
}

#[test]
fn animated_preparation_keeps_strict_texture_and_source_limits() {
    let cache = PreparedModelCache::new(2, 16 * 1024 * 1024);
    let mut limits = ConvertLimits::default();
    let options = GltfImportOptions {
        animation: GltfAnimationSelection::Index(0),
        max_frames: 4096,
        // This fixture has nonzero emission. Preserve it to isolate the sampler and byte limits.
        metallic_roughness_pbr: true,
        ..Default::default()
    };
    // The source fixture uses repeat wrap and unspecified filters, which the native path approximates.
    let approximate: Arc<[u8]> =
        Arc::from(&include_bytes!("../../../fixtures/models/quad.glb")[..]);
    assert!(
        cache
            .prepare_animated_embedded_textured_glb(approximate, &limits, &options)
            .is_err()
    );
    let quad = animated_quad_with_supported_sampler();
    limits.max_bytes = quad.len() as u64 - 1;
    assert!(matches!(
        cache.prepare_animated_embedded_textured_glb(quad.clone(), &limits, &options),
        Err(ImportError::TooLarge { .. })
    ));
    assert_eq!(cache.retained().unwrap(), (0, 0));
    limits.max_bytes += 1;
    let lossy = GltfImportOptions {
        metallic_roughness_pbr: false,
        ..options
    };
    assert!(
        cache
            .prepare_animated_embedded_textured_glb(quad.clone(), &limits, &lossy)
            .is_err()
    );
    cache
        .prepare_animated_embedded_textured_glb(quad, &limits, &options)
        .unwrap();
}
