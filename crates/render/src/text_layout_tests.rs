use super::*;
use cosmic_text::{CacheKeyFlags, LineEnding, LineIter};
use rve_scene::{ClusterOrder, Content, Layer, TextMotion, TextMotionUnit};
use serde_json::json;

fn fonts() -> FontSystem {
    let mut db = cosmic_text::fontdb::Database::new();
    for name in [
        "NotoSans-Regular.ttf",
        "NotoNaskhArabic-Regular.ttf",
        "NotoSansHebrew-Regular.ttf",
    ] {
        db.load_font_data(
            std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../assets/fonts")
                    .join(name),
            )
            .unwrap(),
        );
    }
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

fn cjk_fonts() -> FontSystem {
    let mut db = cosmic_text::fontdb::Database::new();
    for name in [
        "NotoSans-Regular.ttf",
        "NotoSansCJKsc-Regular.otf",
        "NotoNaskhArabic-Regular.ttf",
        "NotoSansHebrew-Regular.ttf",
    ] {
        // Explicit local bytes prevent system fonts from silently satisfying fallback.
        db.load_font_data(
            std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../assets/fonts")
                    .join(name),
            )
            .unwrap(),
        );
    }
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

#[test]
fn cjk_and_right_to_left_fallback_share_an_isolated_font_database() {
    let mut fonts = cjk_fonts();
    let text = "Hello 中文 مرحبا שלום";
    let key = key(text, "Noto Sans", 400.0);
    let snapshot = shape_snapshot(&mut fonts, "mixed-cjk-rtl", &key).unwrap();
    assert_eq!(actual(&snapshot), reference(&mut fonts, &key));
    assert!(snapshot.glyphs.iter().all(|glyph| glyph.glyph_id != 0));
    assert!(
        snapshot
            .glyphs
            .iter()
            .any(|glyph| glyph.bidi_level % 2 == 1)
    );
    assert!(
        snapshot
            .glyphs
            .iter()
            .any(|glyph| glyph.bidi_level % 2 == 0)
    );
    assert!(
        snapshot
            .glyphs
            .iter()
            .map(|glyph| glyph.font_id)
            .collect::<std::collections::HashSet<_>>()
            .len()
            >= 4
    );
}

#[test]
fn cjk_fallback_preserves_utf8_clusters_and_real_glyphs() {
    let text = "Hello 中文 日本語 한국어";
    let mut fonts = cjk_fonts();
    let key = key(text, "Noto Sans", 85.0);
    let first = shape_snapshot(&mut fonts, "cjk", &key).unwrap();
    let second = shape_snapshot(&mut fonts, "cjk", &key).unwrap();
    assert_eq!(actual(&first), reference(&mut fonts, &key));
    assert_eq!(actual(&first), actual(&second));
    assert!(
        first.glyphs.iter().all(|glyph| glyph.glyph_id != 0),
        "missing glyph"
    );
    assert!(
        first
            .glyphs
            .iter()
            .map(|glyph| glyph.font_id)
            .collect::<std::collections::HashSet<_>>()
            .len()
            >= 2
    );
    assert!(
        first
            .glyphs
            .iter()
            .map(|glyph| glyph.visual_run)
            .max()
            .unwrap()
            >= 1
    );
    for glyph in &first.glyphs {
        assert!(text.is_char_boundary(glyph.span.start) && text.is_char_boundary(glyph.span.end));
        assert!(glyph.span.start < glyph.span.end && glyph.span.end <= text.len());
        assert!(glyph.advance.is_finite() && glyph.advance > 0.0);
    }
    // The simplified-Chinese font is an explicit fallback; regional glyph forms are not assessed.
    for ch in ['中', '文', '日', '本', '語', '한', '국', '어'] {
        let byte = text.find(ch).unwrap();
        let glyph = first
            .glyphs
            .iter()
            .find(|glyph| glyph.span.contains(&byte))
            .unwrap();
        let face = fonts.db().face(glyph.font_id).unwrap();
        assert!(
            face.families
                .iter()
                .any(|(family, _)| family == "Noto Sans CJK SC")
        );
    }
}

fn key(text: &str, family: &str, width: f64) -> TextKey {
    TextKey {
        scope: [0; 32],
        text: text.into(),
        family: family.into(),
        size: 22_f64.to_bits(),
        max_width: width.to_bits(),
        single_line: false,
        direction: None,
        canvas_baseline_metrics: false,
    }
}

fn text_layer(text: &str) -> Layer {
    serde_json::from_value(json!({
        "id":"words","content":{"type":"text","text":text,"font":"noto","size":22,"max_width":400},
        "color":[1,1,1,1],"text_motion":{"unit":"shaped_cluster"}
    }))
    .unwrap()
}

#[derive(Debug, PartialEq)]
struct ReferenceGlyph {
    span: Range<usize>,
    font: cosmic_text::fontdb::ID,
    glyph: u16,
    weight: cosmic_text::fontdb::Weight,
    flags: CacheKeyFlags,
    size: f64,
    position: [f64; 2],
    offsets: [f64; 2],
    advance: f64,
    bidi: u8,
    line: usize,
    run: usize,
    baseline: f64,
    top: f64,
}

fn reference(fonts: &mut FontSystem, key: &TextKey) -> Vec<ReferenceGlyph> {
    let size = f64::from_bits(key.size) as f32;
    let mut buffer = Buffer::new(fonts, Metrics::new(size, size * 1.25));
    buffer.set_size(Some(f64::from_bits(key.max_width) as f32), None);
    buffer.set_text(
        &key.text,
        &Attrs::new().family(Family::Name(&key.family)),
        Shaping::Advanced,
        None,
    );
    buffer.shape_until_scroll(fonts, false);
    // This oracle derives source offsets from COSMIC's public LineIter rather than snapshot internals.
    let mut lines: Vec<_> = LineIter::new(&key.text).collect();
    if lines
        .last()
        .is_none_or(|(_, ending)| *ending != LineEnding::None)
    {
        lines.push((key.text.len()..key.text.len(), LineEnding::None));
    }
    buffer
        .layout_runs()
        .enumerate()
        .flat_map(|(run_i, run)| {
            let start = lines[run.line_i].0.start;
            run.glyphs.iter().map(move |glyph| ReferenceGlyph {
                span: start + glyph.start..start + glyph.end,
                font: glyph.font_id,
                glyph: glyph.glyph_id,
                weight: glyph.font_weight,
                flags: glyph.cache_key_flags,
                size: f64::from(glyph.font_size),
                position: [f64::from(glyph.x), f64::from(glyph.y)],
                offsets: [f64::from(glyph.x_offset), f64::from(glyph.y_offset)],
                advance: f64::from(glyph.w),
                bidi: glyph.level.number(),
                line: run.line_i,
                run: run_i,
                baseline: f64::from(run.line_y),
                top: f64::from(run.line_top),
            })
        })
        .collect()
}

fn actual(snapshot: &TextLayoutSnapshot) -> Vec<ReferenceGlyph> {
    snapshot
        .glyphs
        .iter()
        .map(|glyph| ReferenceGlyph {
            span: glyph.span.clone(),
            font: glyph.font_id,
            glyph: glyph.glyph_id,
            weight: glyph.font_weight,
            flags: glyph.cache_flags,
            size: glyph.font_size,
            position: glyph.position,
            offsets: glyph.offsets,
            advance: glyph.advance,
            bidi: glyph.bidi_level,
            line: glyph.source_line,
            run: glyph.visual_run,
            baseline: glyph.baseline,
            top: glyph.line_top,
        })
        .collect()
}

#[test]
fn multilingual_records_equal_independent_unanimated_cosmic_layout() {
    for (text, family, width) in [
        ("İ ı ş ğ I\u{0307} e\u{0301} office", "Noto Sans", 1000.0),
        ("لَا السَّلَامُ عَلَيْكُمْ", "Noto Naskh Arabic", 90.0),
        ("שָׁ שלום abc 12", "Noto Sans Hebrew", 80.0),
        ("abc مرحبا שלום", "Noto Sans", 130.0),
        ("A\nB\r\nC\rD\n\rE\n", "Noto Sans", 400.0),
        (" \t A  \t", "Noto Sans", 400.0),
        ("", "Noto Sans", 400.0),
    ] {
        let mut fonts = fonts();
        let key = key(text, family, width);
        let snapshot = shape_snapshot(&mut fonts, "fixture", &key).unwrap();
        assert_eq!(actual(&snapshot), reference(&mut fonts, &key), "{text:?}");
        assert!(
            snapshot
                .clusters
                .windows(2)
                .all(|pair| pair[0].span.end <= pair[1].span.start)
        );
        assert!(snapshot.bytes <= MAX_CACHED_TEXT_BYTES);
        for (index, glyph) in snapshot.glyphs.iter().enumerate() {
            let cluster = &snapshot.clusters[glyph.cluster];
            assert!(cluster.span.start <= glyph.span.start && glyph.span.end <= cluster.span.end);
            assert!(cluster.glyph_indices.contains(&index));
            assert!(
                text.is_char_boundary(cluster.span.start)
                    && text.is_char_boundary(cluster.span.end)
            );
        }
        let mut layer = text_layer(text);
        if let Content::Text { max_width, .. } = &mut layer.content {
            *max_width = width;
        }
        snapshot.validate_features(&layer).unwrap();
    }
}

#[test]
fn hard_endings_and_trailing_empty_line_have_exact_original_ranges() {
    let text = "A\nB\r\nC\rD\n\rE\n";
    let snapshot = shape_snapshot(&mut fonts(), "fixture", &key(text, "Noto Sans", 400.0)).unwrap();
    assert_eq!(
        snapshot.line_ranges,
        [0..1, 2..3, 5..6, 7..8, 10..11, 12..12]
    );
    assert_eq!(
        snapshot
            .clusters
            .iter()
            .map(|cluster| cluster.span.clone())
            .collect::<Vec<_>>(),
        [0..1, 2..3, 5..6, 7..8, 10..11]
    );
    assert_eq!(snapshot.glyphs.len(), 5);
    let empty = shape_snapshot(&mut fonts(), "fixture", &key("", "Noto Sans", 400.0)).unwrap();
    assert_eq!(empty.line_ranges.len(), 1);
    assert_eq!(empty.line_ranges[0], 0..0);
}

#[test]
fn spaces_keep_advance_rank_and_inkless_anchor_while_newlines_do_not() {
    let snapshot =
        shape_snapshot(&mut fonts(), "fixture", &key("a  b\n ", "Noto Sans", 400.0)).unwrap();
    assert_eq!(snapshot.clusters.len(), 5);
    for cluster in &snapshot.clusters {
        if &snapshot.key.text[cluster.span.clone()] == " " {
            assert!(
                cluster
                    .glyph_indices
                    .iter()
                    .all(|i| snapshot.glyphs[*i].bitmap.is_none())
            );
            assert!(
                cluster
                    .glyph_indices
                    .iter()
                    .all(|i| snapshot.glyphs[*i].advance > 0.0)
            );
            assert_eq!(cluster.baseline_center, cluster.ink_center);
        }
    }
    assert!(
        snapshot
            .clusters
            .iter()
            .all(|cluster| !snapshot.key.text[cluster.span.clone()].contains('\n'))
    );
}

#[test]
fn actual_ligature_combining_and_rtl_clusters_are_atomic_and_fallback_faces_survive() {
    let mut fonts = fonts();
    let latin = shape_snapshot(
        &mut fonts,
        "latin",
        &key("office I\u{0307} e\u{0301}", "Noto Sans", 400.0),
    )
    .unwrap();
    assert!(
        latin
            .clusters
            .iter()
            .any(|cluster| &latin.key.text[cluster.span.clone()] == "ffi")
    );
    assert!(
        latin
            .clusters
            .iter()
            .any(|cluster| &latin.key.text[cluster.span.clone()] == "I\u{0307}")
    );
    assert!(
        latin
            .clusters
            .iter()
            .any(|cluster| &latin.key.text[cluster.span.clone()] == "e\u{0301}")
    );
    let hebrew =
        shape_snapshot(&mut fonts, "hebrew", &key("שָׁ", "Noto Sans Hebrew", 400.0)).unwrap();
    assert_eq!(hebrew.clusters.len(), 1);
    assert_eq!(hebrew.clusters[0].span, 0..6);
    assert!(hebrew.glyphs.iter().all(|glyph| glyph.bidi_level % 2 == 1));
    let arabic =
        shape_snapshot(&mut fonts, "arabic", &key("بَ", "Noto Naskh Arabic", 400.0)).unwrap();
    assert_eq!(arabic.clusters.len(), 1);
    assert_eq!(arabic.clusters[0].span, 0..4);
    let mixed = shape_snapshot(
        &mut fonts,
        "mixed",
        &key("abc مرحبا שלום", "Noto Sans", 400.0),
    )
    .unwrap();
    let faces: std::collections::HashSet<_> =
        mixed.glyphs.iter().map(|glyph| glyph.font_id).collect();
    assert!(
        faces.len() >= 3,
        "explicit Latin/Arabic/Hebrew fallback must remain visible in snapshot"
    );
}

#[test]
fn overlapping_source_spans_merge_transitively_but_adjacent_spans_stay_distinct() {
    let mut snapshot =
        shape_snapshot(&mut fonts(), "fixture", &key("abcd", "Noto Sans", 400.0)).unwrap();
    for (glyph, span) in snapshot.glyphs.iter_mut().zip([0..2, 1..3, 3..4, 0..1]) {
        glyph.span = span;
    }
    let mut bytes = 0;
    let clusters = assemble_clusters(&mut snapshot.glyphs, &mut bytes).unwrap();
    assert_eq!(clusters.len(), 2);
    assert_eq!(clusters[0].span, 0..3);
    assert_eq!(clusters[0].glyph_indices, [0, 1, 3]);
    assert_eq!(clusters[1].span, 3..4);
    assert_eq!(clusters[1].glyph_indices, [2]);
    snapshot.clusters = clusters;
    let error = snapshot
        .validate_features(&text_layer("abcd"))
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("interleaves") && error.contains("0..3"));
}

fn karaoke_layer(text: &str, start: usize, end: usize) -> Layer {
    let mut layer = text_layer(text);
    layer.karaoke=Some(serde_json::from_value(json!({
        "clock":{"type":"root_audio_word_cues"},"bindings":[{"cue_index":0,"byte_start":start,"byte_end":end}],
        "mode":"step","before_color":[1,1,1,1],"active_color":[1,0,0,1],"after_color":[0,1,0,1]
    })).unwrap());
    layer
}

#[test]
fn full_shaped_bindings_pass_and_partial_ligature_or_combining_bindings_fail() {
    for (text, good, partial) in [
        ("office", 1..4, 1..2),
        ("I\u{0307}", 0..3, 0..1),
        ("שָׁ", 0..6, 0..2),
    ] {
        let snapshot =
            shape_snapshot(&mut fonts(), "words", &key(text, "Noto Sans", 400.0)).unwrap();
        snapshot
            .validate_features(&karaoke_layer(text, good.start, good.end))
            .unwrap();
        let error = snapshot
            .validate_features(&karaoke_layer(text, partial.start, partial.end))
            .err()
            .unwrap()
            .to_string();
        assert!(
            error.contains("partially selects shaped cluster"),
            "{error}"
        );
    }
}

#[test]
fn schedule_uses_actual_clusters_checked_u128_and_allows_exact_u64_endpoint() {
    let snapshot = shape_snapshot(&mut fonts(), "words", &key("ffi", "Noto Sans", 400.0)).unwrap();
    assert_eq!(snapshot.clusters.len(), 1);
    let mut layer = text_layer("ffi");
    layer.text_motion = Some(TextMotion {
        unit: TextMotionUnit::ShapedCluster,
        order: ClusterOrder::Logical,
        anchor: rve_scene::ClusterAnchor::BaselineCenter,
        start_frame: u64::MAX - 2,
        stagger_frames: u64::MAX,
        tracks: vec![rve_scene::Track {
            property: rve_scene::Property::X,
            keyframes: vec![rve_scene::Keyframe {
                frame: 2,
                value: 0.0,
                easing: rve_scene::Easing::Linear,
            }],
        }],
    });
    snapshot.validate_features(&layer).unwrap();
    layer.text_motion.as_mut().unwrap().start_frame += 1;
    assert!(snapshot.validate_features(&layer).is_err());
    let two = shape_snapshot(&mut fonts(), "words", &key("a b", "Noto Sans", 400.0)).unwrap();
    layer.content = Content::Text {
        text: "a b".into(),
        font: "noto".into(),
        size: 22.0,
        max_width: 400.0,
    };
    layer.text_motion.as_mut().unwrap().start_frame = 0;
    assert!(two.validate_features(&layer).is_err());
    let empty = shape_snapshot(&mut fonts(), "words", &key("", "Noto Sans", 400.0)).unwrap();
    if let Content::Text { text, .. } = &mut layer.content {
        text.clear();
    }
    empty.validate_features(&layer).unwrap();
}

#[test]
fn malformed_size_and_expansion_budgets_fail_without_unbounded_retained_pixels() {
    for size in [f64::NAN, f64::INFINITY, 0.0, -1.0, f64::from_bits(1)] {
        let mut key = key("a", "Noto Sans", 400.0);
        key.size = size.to_bits();
        assert!(shape_snapshot(&mut fonts(), "fixture", &key).is_err());
    }
    let too_many = " ".repeat(MAX_TEXT_GLYPHS + 1);
    assert!(matches!(
        shape_snapshot(&mut fonts(), "fixture", &key(&too_many, "Noto Sans", 400.0)),
        Err(RenderError::ResourceLimit(_))
    ));
    let mut large = key(&"W".repeat(64), "Noto Sans", 1_000_000.0);
    large.size = 1024_f64.to_bits();
    assert!(matches!(
        shape_snapshot(&mut fonts(), "fixture", &large),
        Err(RenderError::ResourceLimit(_))
    ));
}

#[test]
fn immutable_layout_identity_repeats_across_explicit_databases_and_tracks_metadata_and_masks() {
    let key = key("office שָׁ", "Noto Sans", 400.0);
    let mut snapshot = shape_snapshot(&mut fonts(), "first-instance", &key).unwrap();
    let other = shape_snapshot(&mut fonts(), "another-instance", &key).unwrap();
    assert_eq!(
        snapshot.identity, other.identity,
        "instance names and fresh explicit font databases must not alter immutable shape identity"
    );
    let base = snapshot.identity;
    snapshot.glyphs[0].offsets[0] += 0.125;
    assert_ne!(layout_identity(&snapshot), base);
    snapshot.glyphs[0].offsets[0] -= 0.125;
    snapshot.glyphs[0].bidi_level ^= 1;
    assert_ne!(layout_identity(&snapshot), base);
    snapshot.glyphs[0].bidi_level ^= 1;
    snapshot.clusters[0].baseline_center[0] += 1.0;
    assert_ne!(layout_identity(&snapshot), base);
    snapshot.clusters[0].baseline_center[0] -= 1.0;
    let bitmap = snapshot
        .glyphs
        .iter_mut()
        .find_map(|glyph| glyph.bitmap.as_mut())
        .unwrap();
    let before = bitmap.pixels[0][3];
    bitmap.pixels[0][3] = if before == 0.0 { 1.0 } else { 0.0 };
    assert_ne!(layout_identity(&snapshot), base);
}
