//! Explicit root sample cues become non-anticipating exclusive caption windows.
use rve_project::style::{
    CaptionCueBinding, CaptionCueScript, CaptionSequenceLayout, RecipeRequest, compile,
    inspect_caption_reading, prepare_caption_cues, prepare_caption_cues_preroll,
    prepare_caption_sequence, prepare_caption_srt,
};
use rve_scene::{AudioTimeline, AudioWordCue, Content};

fn fixture() -> (CaptionSequenceLayout, RecipeRequest, CaptionCueScript) {
    let layout: CaptionSequenceLayout = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.layout.json"
    ))
    .unwrap();
    let mut request: RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.request.json"
    ))
    .unwrap();
    request.canvas.fps = rve_scene::FrameRate::new(30_000, 1001).unwrap();
    request.audio = Some(AudioTimeline {
        sample_rate: 48_000,
        channels: 2,
        assets: vec![],
        tracks: vec![],
        word_cues: ["İlk söz", "עברית", "مرحبا", "Final cue"]
            .into_iter()
            .enumerate()
            .map(|(i, text)| AudioWordCue {
                text: text.into(),
                start_sample: if i == 0 { 1 } else { i as u64 * 48_048 },
                end_sample: (i as u64 + 1) * 48_048,
            })
            .collect(),
    });
    let script = CaptionCueScript {
        version: 1,
        bindings: layout
            .captions
            .iter()
            .enumerate()
            .map(|(i, c)| CaptionCueBinding {
                role: c.role.clone(),
                first_cue: i,
                last_cue: i,
                entrance_frames: 2,
                exit_frames: 2,
            })
            .collect(),
    };
    (layout, request, script)
}

#[test]
fn reading_estimates_use_exact_hold_clock_and_explicit_scalar_count() {
    let (layout, mut request, _) = fixture();
    request.audio = None;
    // Combining marks and spaces are scalar values, not visual glyph counts.
    request
        .content
        .text
        .insert("a".into(), "e\u{301} אב".into());
    let fractional = inspect_caption_reading(&layout, &request, 10).unwrap();
    assert_eq!(fractional[0].unicode_scalars, 5);
    assert_eq!(
        (fractional[0].hold_start_frame, fractional[0].hold_end_frame),
        (6, 20)
    );
    assert!(fractional[0].exceeds_max_scalars_per_second);
    assert!(
        !inspect_caption_reading(&layout, &request, 11).unwrap()[0].exceeds_max_scalars_per_second
    );

    // Exactly ten scalars per second passes; the comparison must not round upward.
    request.canvas.fps = rve_scene::FrameRate::new(30, 1).unwrap();
    request.timeline.events.insert("a_out".into(), 21);
    assert!(
        !inspect_caption_reading(&layout, &request, 10).unwrap()[0].exceeds_max_scalars_per_second
    );
    assert!(
        inspect_caption_reading(&layout, &request, 9).unwrap()[0].exceeds_max_scalars_per_second
    );
    assert!(inspect_caption_reading(&layout, &request, 0).is_err());
    assert!(inspect_caption_reading(&layout, &request, 1001).is_err());
    request.timeline.events.insert("a_out".into(), 6);
    assert!(inspect_caption_reading(&layout, &request, 10).is_err());
}

#[test]
fn srt_blocks_append_and_drive_preroll_without_changing_existing_indices() {
    let (mut layout, mut request, mut script) = fixture();
    layout.captions.truncate(2);
    script.bindings.truncate(2);
    script.version = 2;
    for (index, binding) in script.bindings.iter_mut().enumerate() {
        binding.first_cue = index + 1;
        binding.last_cue = index + 1;
    }
    let audio = request.audio.as_mut().unwrap();
    audio.sample_rate = 44_100;
    audio.word_cues = vec![AudioWordCue {
        text: "prior".into(),
        start_sample: 0,
        end_sample: 10,
    }];
    let original = request.clone();
    let source = "1\r\n00:00:00,334 --> 00:00:00,667\r\nİlk satır\r\nikinci satır\r\n\r\n2\r\n00:00:01,334 --> 00:00:01,667\r\nשלום\r\n";
    let prepared = prepare_caption_srt(&layout, &request, &script, source.as_bytes()).unwrap();
    assert_eq!(request, original);
    let audio = prepared.request.audio.as_ref().unwrap();
    assert_eq!(
        audio.word_cues[0],
        original.audio.as_ref().unwrap().word_cues[0]
    );
    assert_eq!(
        (
            audio.word_cues[1].start_sample,
            audio.word_cues[1].end_sample
        ),
        (14_730, 29_415)
    );
    assert_eq!(
        (
            audio.word_cues[2].start_sample,
            audio.word_cues[2].end_sample
        ),
        (58_830, 73_515)
    );
    assert_eq!(
        prepared.request.content.text["a"],
        "İlk satır\nikinci satır"
    );
    assert_eq!(prepared.request.content.text["b"], "שלום");
    assert_eq!(
        (
            prepared.placements[0].start_frame,
            prepared.placements[0].end_frame
        ),
        (9, 22)
    );
    assert_eq!(
        (
            prepared.placements[1].start_frame,
            prepared.placements[1].end_frame
        ),
        (38, 52)
    );
    // Reject invalid blocks and any overlap with the preserved prefix without changing it.
    assert!(prepare_caption_srt(&layout, &request, &script, b"broken").is_err());
    let overlap = b"1\n00:00:00,000 --> 00:00:00,667\nx\n";
    assert!(prepare_caption_srt(&layout, &request, &script, overlap).is_err());
    assert_eq!(request, original);
}

#[test]
fn preroll_keeps_the_complete_cue_interval_visible_and_rejects_collisions() {
    let (mut layout, mut request, mut script) = fixture();
    layout.captions.truncate(2);
    script.bindings.truncate(2);
    script.version = 2;
    let audio = request.audio.as_mut().unwrap();
    audio.word_cues.truncate(2);
    audio.word_cues[0].start_sample = 16_016;
    audio.word_cues[0].end_sample = 32_032;
    audio.word_cues[1].start_sample = 48_048;
    audio.word_cues[1].end_sample = 64_064;
    let result = prepare_caption_cues_preroll(&layout, &request, &script).unwrap();
    assert_eq!(
        result
            .placements
            .iter()
            .map(|p| (p.start_frame, p.end_frame))
            .collect::<Vec<_>>(),
        vec![(8, 22), (28, 42)]
    );
    assert_eq!(
        result.request.timeline.events[&layout.captions[0].settle_event],
        10
    );
    assert_eq!(
        result.request.timeline.events[&layout.captions[0].out_event],
        20
    );
    let scene = compile(&prepare_caption_sequence(&layout).unwrap(), &result.request)
        .unwrap()
        .scene;
    assert_eq!(
        (scene.layers[0].start_frame, scene.layers[0].end_frame),
        (8, Some(22))
    );
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/caption-sequence");
    let mut renderer = rve_render::Renderer::new(&scene, &root).unwrap();
    let blank = renderer.render(&scene, 0).unwrap();
    assert_eq!(renderer.render(&scene, 8).unwrap(), blank);
    let fully_visible = renderer.render(&scene, 10).unwrap();
    assert_ne!(fully_visible, blank);
    assert_eq!(renderer.render(&scene, 19).unwrap(), fully_visible);
    assert_eq!(renderer.render(&scene, 20).unwrap(), fully_visible);
    assert_eq!(renderer.render(&scene, 22).unwrap(), blank);
    // Adjacent words with insufficient gap cannot both receive their requested
    // entrances and exits without simultaneous caption panels.
    let mut overlap = request.clone();
    overlap.audio.as_mut().unwrap().word_cues[1].start_sample = 32_033;
    assert!(prepare_caption_cues_preroll(&layout, &overlap, &script).is_err());
    let mut early = request.clone();
    early.audio.as_mut().unwrap().word_cues[0].start_sample = 1;
    assert!(prepare_caption_cues_preroll(&layout, &early, &script).is_err());
    let mut overflow = script.clone();
    overflow.bindings[1].exit_frames = u64::MAX;
    assert!(prepare_caption_cues_preroll(&layout, &request, &overflow).is_err());
    let mut too_long = script.clone();
    too_long.bindings[1].exit_frames = 81;
    assert!(prepare_caption_cues_preroll(&layout, &request, &too_long).is_err());
    assert!(prepare_caption_cues(&layout, &request, &script).is_err());
}

#[test]
fn fractional_clock_cues_generate_text_and_exclusive_windows_without_anticipation() {
    let (layout, request, script) = fixture();
    let original = request.clone();
    let prepared = prepare_caption_cues(&layout, &request, &script).unwrap();
    assert_eq!(request, original);
    assert_eq!(
        prepared
            .placements
            .iter()
            .map(|p| (p.start_frame, p.end_frame))
            .collect::<Vec<_>>(),
        vec![(1, 30), (30, 60), (60, 90), (90, 120)]
    );
    for (i, c) in layout.captions.iter().enumerate() {
        let p = &prepared.placements[i];
        assert_eq!(
            prepared.request.content.text[&c.slot],
            request.audio.as_ref().unwrap().word_cues[i].text
        );
        assert_eq!(
            prepared.request.timeline.events[&c.settle_event],
            p.start_frame + 2
        );
        assert_eq!(
            prepared.request.timeline.events[&c.out_event],
            p.end_frame - 2
        );
        let sample = request.audio.as_ref().unwrap().word_cues[i].start_sample;
        // Cross multiplication proves the ceiling boundary independently of f64.
        assert!(u128::from(p.start_frame) * 48_000 * 1001 >= u128::from(sample) * 30_000);
        assert!(u128::from(p.start_frame - 1) * 48_000 * 1001 < u128::from(sample) * 30_000);
    }
    let scene = compile(
        &prepare_caption_sequence(&layout).unwrap(),
        &prepared.request,
    )
    .unwrap()
    .scene;
    for (layer, p) in scene.layers.iter().zip(&prepared.placements) {
        assert!(matches!(layer.content, Content::Composition { .. }));
        assert_eq!(
            (layer.start_frame, layer.end_frame),
            (p.start_frame, Some(p.end_frame))
        );
    }
    let mut combined_layout = layout.clone();
    combined_layout.captions.truncate(1);
    let mut combined_script = script.clone();
    combined_script.bindings.truncate(1);
    combined_script.bindings[0].last_cue = 1;
    let combined = prepare_caption_cues(&combined_layout, &request, &combined_script).unwrap();
    assert_eq!(combined.request.content.text["a"], "İlk söz עברית");
    assert_eq!(combined.placements[0].end_frame, 60);
}

#[test]
fn cue_binding_rejects_reordering_overlap_conflicts_and_unrepresentable_windows() {
    let (layout, request, script) = fixture();
    let mut cases = Vec::new();
    let mut s = script.clone();
    s.version = 2;
    cases.push(s);
    let mut s = script.clone();
    s.bindings[1].first_cue = 0;
    cases.push(s);
    let mut s = script.clone();
    s.bindings[1].role = s.bindings[0].role.clone();
    cases.push(s);
    let mut s = script.clone();
    s.bindings[0].last_cue = usize::MAX;
    cases.push(s);
    let mut s = script.clone();
    s.bindings[0].entrance_frames = 0;
    cases.push(s);
    let mut s = script.clone();
    s.bindings[0].entrance_frames = u64::MAX;
    cases.push(s);
    let mut s = script.clone();
    s.bindings[0].entrance_frames = 28;
    cases.push(s);
    for s in cases {
        assert!(prepare_caption_cues(&layout, &request, &s).is_err());
    }
    let mut invalid = request.clone();
    invalid.audio.as_mut().unwrap().word_cues[1].start_sample = 1;
    assert!(prepare_caption_cues(&layout, &invalid, &script).is_err());
    let mut invalid = request.clone();
    invalid.audio.as_mut().unwrap().word_cues[3].end_sample += 1;
    assert!(prepare_caption_cues(&layout, &invalid, &script).is_err());
    let mut conflict = layout.clone();
    conflict.captions[1].start_event = conflict.captions[0].start_event.clone();
    assert!(prepare_caption_cues(&conflict, &request, &script).is_err());
    let mut conflict = layout.clone();
    conflict.captions[1].slot = conflict.captions[0].slot.clone();
    assert!(prepare_caption_cues(&conflict, &request, &script).is_err());
    assert_eq!(request, fixture().1);
}

#[test]
fn opt_in_graphemes_count_combining_sequences_and_use_exact_frame_rates() {
    use rve_project::style::inspect_caption_reading_with_graphemes;
    let (layout, mut request, _) = fixture();
    request.audio = None;
    request
        .content
        .text
        .insert("a".into(), "e\u{301} אב".into());
    let legacy = inspect_caption_reading(&layout, &request, 10).unwrap();
    let legacy_json = serde_json::to_value(&legacy[0]).unwrap();
    assert!(legacy_json.get("grapheme_clusters").is_none());
    let fractional = inspect_caption_reading_with_graphemes(&layout, &request, 10, 8).unwrap();
    assert_eq!(fractional[0].scalar.unicode_scalars, 5);
    assert_eq!(fractional[0].grapheme_clusters, 4);
    assert!(fractional[0].exceeds_max_graphemes_per_second);
    assert!(
        !inspect_caption_reading_with_graphemes(&layout, &request, 10, 9).unwrap()[0]
            .exceeds_max_graphemes_per_second
    );
    // Four clusters over exactly half a second are at, not above, eight per second.
    request.canvas.fps = rve_scene::FrameRate::new(30, 1).unwrap();
    request.timeline.events.insert("a_out".into(), 21);
    assert!(
        !inspect_caption_reading_with_graphemes(&layout, &request, 10, 8).unwrap()[0]
            .exceeds_max_graphemes_per_second
    );
    assert!(
        inspect_caption_reading_with_graphemes(&layout, &request, 10, 7).unwrap()[0]
            .exceeds_max_graphemes_per_second
    );
    // A joined emoji is one extended grapheme despite multiple scalar values.
    request
        .content
        .text
        .insert("a".into(), "e\u{301} 👩\u{200d}🚀".into());
    let joined = inspect_caption_reading_with_graphemes(&layout, &request, 100, 100).unwrap();
    assert_eq!(joined[0].scalar.unicode_scalars, 6);
    assert_eq!(joined[0].grapheme_clusters, 3);
    assert!(inspect_caption_reading_with_graphemes(&layout, &request, 10, 0).is_err());
    assert!(inspect_caption_reading_with_graphemes(&layout, &request, 10, 1001).is_err());
}

#[test]
fn srt_cues_and_grapheme_timing_share_the_fractional_frame_clock() {
    use rve_project::style::inspect_caption_reading_with_graphemes;
    let (mut layout, mut request, mut script) = fixture();
    layout.captions.truncate(2);
    script.bindings.truncate(2);
    script.version = 3;
    let audio = request.audio.as_mut().unwrap();
    audio.sample_rate = 44_100;
    audio.word_cues.clear();
    let source = "1\n00:00:00,334 --> 00:00:00,667\nİe\u{301} 👩\u{200d}🚀\n\n2\n00:00:01,334 --> 00:00:01,667\nא\u{05b7}ב\n";
    let prepared = prepare_caption_srt(&layout, &request, &script, source.as_bytes()).unwrap();
    let report =
        inspect_caption_reading_with_graphemes(&layout, &prepared.request, 1000, 1000).unwrap();
    assert_eq!(
        (
            report[0].scalar.unicode_scalars,
            report[0].grapheme_clusters
        ),
        (7, 4)
    );
    assert_eq!(
        (
            report[1].scalar.unicode_scalars,
            report[1].grapheme_clusters
        ),
        (3, 2)
    );
    let cues = &prepared.request.audio.as_ref().unwrap().word_cues;
    for (entry, cue) in report.iter().zip(cues) {
        // The full hold begins at the previous frame and ends at the following frame.
        let ticks = u128::from(prepared.request.canvas.fps.denominator) * 44_100;
        let fps = u128::from(prepared.request.canvas.fps.numerator);
        let start_frame = u128::from(entry.scalar.hold_start_frame) * ticks;
        let end_frame = u128::from(entry.scalar.hold_end_frame) * ticks;
        let start_sample = u128::from(cue.start_sample) * fps;
        let end_sample = u128::from(cue.end_sample) * fps;
        assert!(start_frame <= start_sample && start_sample - start_frame < ticks);
        assert!(end_frame >= end_sample && end_frame - end_sample < ticks);
        assert!(!entry.exceeds_max_graphemes_per_second);
    }
}

#[test]
fn full_hold_preroll_rejects_a_collision_hidden_by_ceiling_start() {
    use rve_project::style::prepare_caption_cues_full_hold;
    let (mut layout, mut request, mut script) = fixture();
    layout.captions.truncate(2);
    script.bindings.truncate(2);
    let audio = request.audio.as_mut().unwrap();
    audio.word_cues.truncate(2);
    audio.word_cues[0].start_sample = 16_016;
    audio.word_cues[0].end_sample = 32_032;
    // This starts just after frame 23; ceiling and floor differ by one frame.
    audio.word_cues[1].start_sample = 36_837;
    audio.word_cues[1].end_sample = 48_048;
    script.version = 2;
    let ceiling = prepare_caption_cues_preroll(&layout, &request, &script).unwrap();
    assert_eq!(ceiling.placements[0].end_frame, 22);
    assert_eq!(ceiling.placements[1].start_frame, 22);
    script.version = 3;
    assert!(prepare_caption_cues_full_hold(&layout, &request, &script).is_err());
    // A start between frames 1 and 2 leaves too little room for a two-frame entrance.
    request.audio.as_mut().unwrap().word_cues[0].start_sample = 1_602;
    assert!(prepare_caption_cues_full_hold(&layout, &request, &script).is_err());
}
