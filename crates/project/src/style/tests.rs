//! Independent geometry, exact-clock, source-boundary and content-reuse checks.
use super::*;
use rve_scene::{Content, Property};
use serde_json::json;
use std::path::Path;

#[test]
fn published_authoring_and_catalogue_contracts_remain_frozen() {
    // Adding future scene primitives must not silently widen a published authoring contract.
    for (generated, published) in [
        (
            definition_schema(),
            include_str!("../../../../schema/recipe-definition-v1.schema.json"),
        ),
        (
            request_schema(),
            include_str!("../../../../schema/recipe-request-v1.schema.json"),
        ),
        (
            catalogue::catalogue_schema(),
            include_str!("../../../../schema/styles-catalogue-v2.schema.json"),
        ),
        (
            timing_overlay_schema(),
            include_str!("../../../../schema/recipe-timing-overlay-v1.schema.json"),
        ),
        (
            boil_overlay_schema(),
            include_str!("../../../../schema/recipe-boil-overlay-v1.schema.json"),
        ),
    ] {
        assert_eq!(
            generated,
            serde_json::from_str::<serde_json::Value>(published).unwrap()
        );
    }
}

fn number(value: f64) -> NumberExpr {
    NumberExpr::Literal { value }
}
fn definition() -> RecipeDefinition {
    serde_json::from_value(json!({"authoring_version":1,"id":"reusable-study","revision":1,"name":"Original reusable study","description":"Independent generic content test","background":{"type":"token","name":"background"},"parameters":{"radius":{"default":2,"minimum":1,"maximum":10}},"nodes":[{"type":"layer","layer":{"role":"hero","content":{"type":"circle","radius":{"type":"parameter","name":"radius"}},"color":{"type":"token","name":"primary"},"transform":{"x":{"type":"canvas","axis":"width","fraction":0.5},"y":{"type":"canvas","axis":"height","fraction":0.5}},"animations":[{"property":"x","keyframes":[{"at":{"type":"event","name":"enter"},"value":{"type":"literal","value":4}},{"at":{"type":"end_before","frames":1},"value":{"type":"literal","value":12}}]}]}}]})).unwrap()
}
fn request() -> RecipeRequest {
    serde_json::from_value(json!({"authoring_version":1,"recipe":{"id":"reusable-study","revision":1},"instance_id":"signal","name":"First original pack","canvas":{"width":16,"height":16,"fps":{"numerator":30,"denominator":1}},"timeline":{"duration_frames":30,"events":{"enter":0}},"content":{"text":{"unused":"Independent Türkçe / 中文 / العربية brief"},"items":{"points":[{"id":"alpha","numbers":{"value":25}},{"id":"beta","numbers":{"value":75}}]}},"theme":{"background":[0,0,0,0],"primary":[1,0,0,1]},"seed":17,"fonts":[],"assets":[]})).unwrap()
}

#[cfg(unix)]
#[test]
fn typed_source_envelopes_preserve_overlays_and_reject_bad_contracts() {
    use std::{fs, sync::atomic::Ordering};
    let root = std::env::temp_dir().join(format!(
        "rve-envelope-{}-{}",
        std::process::id(),
        crate::TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&root).unwrap();
    let store = RecipeSourceStore::new(&root).unwrap();
    let build = RecipeBuild {
        definition: definition(),
        request: request(),
        timing: Some(serde_json::from_value(json!({"timing_version":1,"bindings":[]})).unwrap()),
        liquid_timing: Some(
            serde_json::from_value(json!({"timing_version":1,"bindings":[]})).unwrap(),
        ),
        liquid_timing_v2: None,
        boil: Some(serde_json::from_value(json!({"overlay_version":1,"bindings":[]})).unwrap()),
    };
    let envelope = RecipeSourceEnvelope::compiler1(build);
    let hash = store.store_envelope(&envelope).unwrap();
    assert_eq!(store.load_envelope(&hash).unwrap(), Some(envelope.clone()));
    assert_eq!(store.store_envelope(&envelope).unwrap(), hash);
    let mut changed = envelope.clone();
    changed.recipe.liquid_timing = None;
    changed.recipe.liquid_timing_v2 =
        Some(serde_json::from_value(json!({"timing_version":2,"bindings":[]})).unwrap());
    let other_hash = store.store_envelope(&changed).unwrap();
    assert_ne!(hash, other_hash);
    assert_eq!(store.load_envelope(&other_hash).unwrap(), Some(changed));
    let value = serde_json::to_value(&envelope).unwrap();
    for (field, invalid) in [
        ("format_version", json!(2)),
        ("compiler", json!("other")),
        ("unknown", json!(true)),
    ] {
        let mut bad = value.clone();
        bad[field] = invalid;
        assert!(serde_json::from_value::<RecipeSourceEnvelope>(bad).is_err());
    }
    let mut oversized = envelope.clone();
    oversized.recipe.definition.description = "x".repeat(MAX_SOURCE_BYTES);
    assert!(matches!(
        store.store_envelope(&oversized),
        Err(crate::ProjectError::Invalid(_))
    ));
    fs::write(
        root.join(".rve/recipes").join(format!("{hash}.json")),
        b"{} ",
    )
    .unwrap();
    assert!(store.load_envelope(&hash).is_err());
    fs::remove_dir_all(root).unwrap();
}
fn layer() -> RecipeLayer {
    match definition().nodes.remove(0) {
        RecipeNode::Layer { layer } => *layer,
        _ => unreachable!(),
    }
}

#[test]
fn boil_overlay_targets_concrete_nested_repeated_members_without_widening_v1() {
    let mut value = serde_json::to_value(definition()).unwrap();
    value["nodes"] = json!([{"type":"group","role":"card","nodes":[{"type":"for_each","role":"strokes","items":"points","nodes":[
        {"type":"layer","layer":{"role":"line","content":{"type":"vector","shape":{"source":{"type":"inline","path":{"commands":[
            {"type":"move","to":[1,1]},{"type":"line","to":[12,12]}],"fill_rule":"non_zero"}},"fill":false,
            "stroke":{"width":1,"line_cap":"round","line_join":"round","miter_limit":4,"dash_array":[],"dash_offset":0}}},
            "color":{"type":"token","name":"primary"}}}]}]}]);
    let definition: RecipeDefinition = serde_json::from_value(value).unwrap();
    let request = request();
    let base = compile(&definition, &request).unwrap();
    let overlay_json = json!({"overlay_version":1,"bindings":[{"member_path":["card","strokes","alpha","line"],
        "geometry":{"source_boil":{"path_id":"line","drawing_rate_hz":{"numerator":12,"denominator":1},
            "amplitude":[1,1],"seed":42,"point_ids":["start","end"]}}}]});
    let overlay: BoilOverlay = serde_json::from_value(overlay_json.clone()).unwrap();
    let output = compile_with_boil(&definition, &request, &overlay).unwrap();
    assert_eq!(base.scene.schema_version, 10);
    assert_eq!(output.scene.schema_version, 11);
    assert_eq!(output.compiler1_receipt, base.receipt);
    // The published upgraded scene retains the Compiler1 and boil receipts.
    let current = rve_scene::migrate_to_v35(&output.scene).unwrap();
    let inputs = || BoilRecomposeInput {
        definition: &definition,
        request: &request,
        timing: TimingSource::None,
        boil: &overlay,
    };
    assert!(prepare_boil_recompose(inputs(), &output.receipt(), &current, inputs()).is_ok());
    let persisted = rve_scene::parse_scene_bytes(&serde_json::to_vec(&current).unwrap()).unwrap();
    assert!(prepare_boil_recompose(inputs(), &output.receipt(), &persisted, inputs()).is_ok());
    let mut tampered = current;
    tampered.name.push('!');
    assert!(matches!(
        prepare_boil_recompose(inputs(), &output.receipt(), &tampered, inputs()),
        Err(RecomposeError::SceneModified)
    ));
    let layers = &output.scene.compositions[0].layers;
    assert_eq!(layers.len(), 2);
    assert!(layers[0].geometry.is_some());
    assert!(layers[1].geometry.is_none());
    assert_eq!(
        output.scene_digest,
        blake3::hash(&serde_json::to_vec(&output.scene).unwrap())
            .to_hex()
            .as_str()
    );
    assert_eq!(
        output.overlay_source_hash,
        compile_with_boil(&definition, &request, &overlay)
            .unwrap()
            .overlay_source_hash
    );
    let mut changed = overlay.clone();
    changed.bindings[0]
        .geometry
        .source_boil
        .as_mut()
        .unwrap()
        .seed += 1;
    assert_ne!(
        output.overlay_source_hash,
        compile_with_boil(&definition, &request, &changed)
            .unwrap()
            .overlay_source_hash
    );
    let mut missing = overlay.clone();
    missing.bindings[0].member_path[2] = "absent".into();
    assert!(compile_with_boil(&definition, &request, &missing).is_err());
    let mut duplicate = overlay.clone();
    duplicate.bindings.push(duplicate.bindings[0].clone());
    assert!(compile_with_boil(&definition, &request, &duplicate).is_err());
    let mut invalid = overlay.clone();
    invalid.bindings[0]
        .geometry
        .source_boil
        .as_mut()
        .unwrap()
        .point_ids
        .pop();
    assert!(compile_with_boil(&definition, &request, &invalid).is_err());
    let mut nonfinite = overlay.clone();
    nonfinite.bindings[0]
        .geometry
        .source_boil
        .as_mut()
        .unwrap()
        .amplitude[0] = f64::NAN;
    assert!(compile_with_boil(&definition, &request, &nonfinite).is_err());
    assert!(
        parse_boil_overlay(
            &serde_json::to_vec(&json!({"overlay_version":1,"bindings":[],"unexpected":true}))
                .unwrap()
        )
        .is_err()
    );
}

#[test]
fn timed_boil_recompose_checks_sources_receipt_and_exact_scene_before_replacement() {
    let definition: RecipeDefinition =
        serde_json::from_str(include_str!("../../../../presets/recipes/held-ink-v1.json")).unwrap();
    let mut request: RecipeRequest = serde_json::from_str(include_str!(
        "../../../../examples/held-ink-recipes/harbor.request.json"
    ))
    .unwrap();
    let overlay: BoilOverlay = serde_json::from_str(include_str!(
        "../../../../examples/held-ink-recipes/harbor.boil.json"
    ))
    .unwrap();
    request.timeline.events.insert("start".into(), 10);
    request.timeline.events.insert("end".into(), 80);
    let timing: RecipeTimingOverlay = serde_json::from_value(json!({"timing_version":1,"bindings":[{
        "role_path":["buoy","held-wake"],"start":{"type":"event","name":"start"},"end":{"type":"event","name":"end"}}]})).unwrap();
    let plain = compile_with_boil(&definition, &request, &overlay).unwrap();
    let timed = compile_with_boil_and_timing(
        &definition,
        &request,
        &overlay,
        TimingSource::Vector(&timing),
    )
    .unwrap();
    assert_eq!(timed.scene.schema_version, 11);
    assert!(timed.timing_source_hash.is_some());
    assert_ne!(timed.overlay_source_hash, plain.overlay_source_hash);
    let wake = timed
        .scene
        .compositions
        .iter()
        .flat_map(|c| &c.layers)
        .find(|l| l.id.ends_with("held-wake"))
        .unwrap();
    assert!(wake.geometry.is_some());
    let Content::Vector { shape } = &wake.content else {
        panic!("expected vector");
    };
    let reveal = shape.reveal.as_ref().unwrap();
    assert_eq!(reveal.keyframes[0].frame, 10);
    assert_eq!(reveal.keyframes[1].frame, 80);
    let mut next_request = request.clone();
    next_request.timeline.events.insert("end".into(), 140);
    let mut next_overlay = overlay.clone();
    next_overlay.bindings[0]
        .geometry
        .source_boil
        .as_mut()
        .unwrap()
        .seed += 1;
    let old = || BoilRecomposeInput {
        definition: &definition,
        request: &request,
        timing: TimingSource::Vector(&timing),
        boil: &overlay,
    };
    let next = || BoilRecomposeInput {
        definition: &definition,
        request: &next_request,
        timing: TimingSource::Vector(&timing),
        boil: &next_overlay,
    };
    let persisted: rve_scene::Scene =
        serde_json::from_slice(&serde_json::to_vec(&timed.scene).unwrap()).unwrap();
    let replacement = prepare_boil_recompose(old(), &timed.receipt(), &persisted, next()).unwrap();
    assert_ne!(replacement.scene_digest, timed.scene_digest);
    assert_ne!(replacement.overlay_source_hash, timed.overlay_source_hash);
    let mut forged = timed.receipt();
    forged.boil_source_hash.push('0');
    assert!(matches!(
        prepare_boil_recompose(old(), &forged, &persisted, next()),
        Err(RecomposeError::BoilReceiptMismatch)
    ));
    let mut changed = persisted.clone();
    changed.name.push('!');
    assert!(matches!(
        prepare_boil_recompose(old(), &timed.receipt(), &changed, next()),
        Err(RecomposeError::SceneModified)
    ));
    let mut signed_zero = persisted.clone();
    signed_zero.layers[0].transform.rotation_degrees = -0.0;
    assert!(matches!(
        prepare_boil_recompose(old(), &timed.receipt(), &signed_zero, next()),
        Err(RecomposeError::SceneModified)
    ));
    let mut wrong = next_request.clone();
    wrong.instance_id = "other".into();
    let wrong_input = BoilRecomposeInput {
        definition: &definition,
        request: &wrong,
        timing: TimingSource::Vector(&timing),
        boil: &next_overlay,
    };
    assert!(matches!(
        prepare_boil_recompose(old(), &timed.receipt(), &persisted, wrong_input),
        Err(RecomposeError::IdentityChanged)
    ));
    let plain_legacy =
        compile_with_boil_and_timing(&definition, &request, &overlay, TimingSource::None).unwrap();
    assert_eq!(plain.overlay_source_hash, plain_legacy.overlay_source_hash);
}

#[test]
fn one_source_accepts_independent_content_theme_timing_and_canvas_changes() {
    let definition = definition();
    let first = request();
    let original = compile(&definition, &first).unwrap();
    let mut second = first.clone();
    second.name = "Second content pack".into();
    second.canvas.width = 32;
    second.canvas.height = 48;
    second.parameters.insert("radius".into(), 7.0);
    second.theme.insert("primary".into(), [0.0, 1.0, 1.0, 1.0]);
    second.timeline.events.insert("enter".into(), 3);
    let changed = compile(&definition, &second).unwrap();
    assert_eq!(original.scene.layers[0].id, changed.scene.layers[0].id);
    assert_eq!(
        changed.scene.layers[0].content,
        Content::Circle { radius: 7.0 }
    );
    assert_eq!(changed.scene.layers[0].transform.y, 24.0);
    assert_eq!(changed.scene.layers[0].animations[0].keyframes[0].frame, 3);
    assert_ne!(original.receipt.source_hash, changed.receipt.source_hash);
    assert_ne!(
        original.receipt.generated_members_digest,
        changed.receipt.generated_members_digest
    );
}

#[test]
fn source_only_metadata_changes_do_not_change_expanded_render_state() {
    let definition = definition();
    let mut request = request();
    let first = compile(&definition, &request).unwrap();
    request.content.text.insert(
        "unused".into(),
        "Different original brief, same rendered scene".into(),
    );
    let second = compile(&definition, &request).unwrap();
    assert_eq!(first.scene, second.scene);
    assert_eq!(
        first.receipt.generated_members_digest,
        second.receipt.generated_members_digest
    );
    assert_ne!(first.receipt.source_hash, second.receipt.source_hash);
}

#[test]
fn data_chart_maps_values_to_independent_numeric_rectangles() {
    let mut definition = definition();
    definition.nodes = vec![RecipeNode::BarChart {
        role: "chart".into(),
        items: "points".into(),
        value_field: "value".into(),
        bounds: RecipeRect {
            x: number(2.0),
            y: number(3.0),
            width: number(12.0),
            height: number(8.0),
        },
        domain: [0.0, 100.0],
        color: ColorExpr::Token {
            name: "primary".into(),
        },
        gap: number(2.0),
    }];
    let output = compile(&definition, &request()).unwrap();
    let bars = &output.scene.layers;
    // Domain0..100 maps25/75 to heights2/6; two6px cells retain2px gutters.
    assert_eq!(
        bars[0].content,
        Content::Rect {
            width: 4.0,
            height: 2.0,
            radius: 0.0
        }
    );
    assert_eq!(
        bars[1].content,
        Content::Rect {
            width: 4.0,
            height: 6.0,
            radius: 0.0
        }
    );
    assert_eq!([bars[0].transform.x, bars[0].transform.y], [3.0, 9.0]);
    assert_eq!([bars[1].transform.x, bars[1].transform.y], [9.0, 5.0]);
    let mut input = request();
    input.content.items.get_mut("points").unwrap()[0]
        .numbers
        .insert("value".into(), 101.0);
    assert!(
        compile(&definition, &input)
            .unwrap_err()
            .to_string()
            .contains("outside declared domain")
    );
}

#[test]
fn held_identity_and_seed_domains_survive_item_insertion() {
    let mut definition = definition();
    let mut particle = layer();
    particle.animations.clear();
    particle.content=serde_json::from_value(json!({"type":"particles","emitter":{"seed":8,"start_frame":0,"interval_frames":1,"burst_count":1,"lifetime_frames":3,"emissions":1,"origin":[0,0],"position_spread":[1,1],"velocity_min":[0,0],"velocity_max":[1,1],"acceleration":[0,0]},"radius":{"type":"literal","value":1}})).unwrap();
    particle.effects = vec![rve_scene::Effect::Grain {
        amount: 0.1,
        seed: 9,
        hold_frames: 1,
        clock: rve_scene::EffectClock::Owner,
        chromatic: false,
    }];
    definition.nodes = vec![RecipeNode::ForEach {
        role: "cast".into(),
        items: "points".into(),
        nodes: vec![RecipeNode::Layer {
            layer: Box::new(particle),
        }],
    }];
    let mut request = request();
    let first = compile(&definition, &request).unwrap();
    request.content.items.get_mut("points").unwrap().insert(
        0,
        RecipeItem {
            id: "newcomer".into(),
            text: Default::default(),
            numbers: Default::default(),
        },
    );
    let second = compile(&definition, &request).unwrap();
    assert_eq!(first.scene.layers[0], second.scene.layers[1]);
    assert_eq!(first.scene.layers[1], second.scene.layers[2]);
    assert_ne!(
        second.scene.layers[0].content,
        second.scene.layers[1].content
    );
}

#[test]
fn group_is_real_isolated_composition_and_renders_after_recipe_is_dropped() {
    let mut definition = definition();
    let mut child = layer();
    child.content = RecipeContent::Rect {
        width: number(4.0),
        height: number(4.0),
        radius: number(0.0),
    };
    child.animations.clear();
    child.transform = RecipeTransform::default();
    definition.nodes = vec![RecipeNode::Group {
        role: "assembly".into(),
        transform: RecipeTransform {
            x: number(4.0),
            y: number(5.0),
            opacity: number(0.5),
            ..RecipeTransform::default()
        },
        window: RecipeWindow::default(),
        animations: vec![],
        nodes: vec![RecipeNode::Layer {
            layer: Box::new(child),
        }],
    }];
    let output = compile(&definition, &request()).unwrap();
    let scene = output.scene;
    drop(definition);
    assert_eq!(scene.compositions.len(), 1);
    assert_eq!(scene.layers.len(), 1);
    let frame = rve_render::Renderer::new(&scene, Path::new(env!("CARGO_MANIFEST_DIR")))
        .unwrap()
        .render(&scene, 0)
        .unwrap();
    let pixel = &frame.rgba[(5 * 16 + 4) * 4..(5 * 16 + 4) * 4 + 4];
    assert_eq!(pixel, &[255, 0, 0, 128]);
    assert_eq!(&frame.rgba[..4], &[0, 0, 0, 0]);
}

#[test]
fn exact_event_offsets_keep_high_frame_bits_and_reject_underflow() {
    let definition = definition();
    let mut request = request();
    request.timeline.duration_frames = u64::MAX;
    request
        .timeline
        .events
        .insert("enter".into(), (1 << 53) + 1);
    let output = compile(&definition, &request).unwrap();
    let keys = &output.scene.layers[0].animations[0].keyframes;
    assert_eq!(keys[0].frame, (1 << 53) + 1);
    assert_eq!(keys[1].frame, u64::MAX - 1);
    let mut bad = definition.clone();
    if let RecipeNode::Layer { layer } = &mut bad.nodes[0] {
        layer.window.start = FrameExpr::Event {
            name: "enter".into(),
            offset: i64::MIN,
        };
    }
    assert!(
        compile(&bad, &request)
            .unwrap_err()
            .to_string()
            .contains("representable frame")
    );
}

#[test]
fn group_events_follow_owner_clocks_through_fractional_and_high_time_nesting() {
    let switch_at = |event: &str| RecipeTrack {
        property: Property::X,
        keyframes: vec![
            RecipeKeyframe {
                at: FrameExpr::Frame { frame: 0 },
                value: number(0.0),
                easing: rve_scene::Easing::Step,
            },
            RecipeKeyframe {
                at: FrameExpr::Event {
                    name: event.into(),
                    offset: 0,
                },
                value: number(1.0),
                easing: rve_scene::Easing::Linear,
            },
        ],
    };
    for outer_start in [10, (1 << 53) + 10, u64::MAX - 100] {
        let mut definition = definition();
        let mut direct = layer();
        direct.role = "direct".into();
        direct.transform = RecipeTransform::default();
        direct.animations = vec![switch_at("child")];
        let mut grandchild = direct.clone();
        grandchild.role = "grandchild".into();
        grandchild.animations = vec![switch_at("grandchild")];
        definition.nodes = vec![RecipeNode::Group {
            role: "outer".into(),
            transform: RecipeTransform::default(),
            window: RecipeWindow {
                start: FrameExpr::Frame { frame: outer_start },
                end: None,
            },
            animations: vec![switch_at("owner")],
            nodes: vec![
                RecipeNode::Layer {
                    layer: Box::new(direct),
                },
                RecipeNode::Group {
                    role: "nested".into(),
                    transform: RecipeTransform::default(),
                    window: RecipeWindow {
                        start: FrameExpr::Frame { frame: 3 },
                        end: None,
                    },
                    animations: vec![],
                    nodes: vec![RecipeNode::Layer {
                        layer: Box::new(grandchild),
                    }],
                },
            ],
        }];
        let mut request = request();
        request.timeline.duration_frames = outer_start + 40;
        request.timeline.events = [
            ("owner".into(), outer_start + 5),
            ("child".into(), 15),
            ("grandchild".into(), 2),
        ]
        .into();
        let scene = compile(&definition, &request).unwrap().scene;
        let states = |root: rve_scene::FrameSample| {
            let tree = scene.evaluate_tree_sample(root).unwrap();
            let outer = &tree.layers[0];
            let child = outer.child.as_deref().unwrap();
            let nested = child.layers[1].child.as_deref().unwrap();
            (
                outer.layer.evaluated_transform_sample(tree.frame).x,
                child.layers[0]
                    .layer
                    .evaluated_transform_sample(child.frame)
                    .x,
                nested.layers[0]
                    .layer
                    .evaluated_transform_sample(nested.frame)
                    .x,
                child.frame,
                nested.frame,
            )
        };
        // Start10: owner event15 is root15; child event15 is root25;
        // nested start3 plus grandchild event2 is root10+3+2=15.
        let before_owner = states(rve_scene::FrameSample::new(outer_start + 4, 3, 4).unwrap());
        assert_eq!(
            (before_owner.0, before_owner.1, before_owner.2),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(
            before_owner.3,
            rve_scene::FrameSample::new(4, 3, 4).unwrap()
        );
        assert_eq!(
            before_owner.4,
            rve_scene::FrameSample::new(1, 3, 4).unwrap()
        );
        let owner = states(rve_scene::FrameSample::integer(outer_start + 5));
        assert_eq!((owner.0, owner.1, owner.2), (1.0, 0.0, 1.0));
        assert_eq!(owner.4, rve_scene::FrameSample::integer(2));
        let before_child = states(rve_scene::FrameSample::new(outer_start + 14, 3, 4).unwrap());
        assert_eq!(
            (before_child.0, before_child.1, before_child.2),
            (1.0, 0.0, 1.0)
        );
        assert_eq!(
            before_child.3,
            rve_scene::FrameSample::new(14, 3, 4).unwrap()
        );
        let child = states(rve_scene::FrameSample::integer(outer_start + 15));
        assert_eq!((child.0, child.1, child.2), (1.0, 1.0, 1.0));
        assert_eq!(child.3, rve_scene::FrameSample::integer(15));
    }
}

#[test]
fn expansion_is_rejected_before_materializing_exponential_layers() {
    let mut definition = definition();
    let mut nodes = definition.nodes.clone();
    for index in 0..4 {
        nodes = vec![RecipeNode::ForEach {
            role: format!("repeat{index}"),
            items: "many".into(),
            nodes,
        }];
    }
    definition.nodes = nodes;
    let mut request = request();
    request.content.items.insert(
        "many".into(),
        (0..256)
            .map(|n| RecipeItem {
                id: format!("i{n}"),
                text: Default::default(),
                numbers: Default::default(),
            })
            .collect(),
    );
    assert!(matches!(
        compile(&definition, &request),
        Err(RecipeError::Limit {
            resource: "expanded members",
            ..
        })
    ));
}

#[test]
fn empty_body_loops_still_charge_every_expanded_control_visit() {
    let mut definition = definition();
    let mut nodes = vec![];
    for index in 0..8 {
        nodes = vec![RecipeNode::ForEach {
            role: format!("repeat{index}"),
            items: "many".into(),
            nodes,
        }];
    }
    definition.nodes = nodes;
    let mut request = request();
    request.content.items.insert(
        "many".into(),
        (0..256)
            .map(|n| RecipeItem {
                id: format!("i{n}"),
                text: Default::default(),
                numbers: Default::default(),
            })
            .collect(),
    );
    assert!(matches!(
        compile(&definition, &request),
        Err(RecipeError::Limit {
            resource: "control visits",
            ..
        })
    ));
}

#[test]
fn empty_collections_do_not_hide_unknown_bindings_or_duplicate_roles() {
    let mut definition = definition();
    let mut invalid = layer();
    invalid.content = RecipeContent::Circle {
        radius: NumberExpr::Parameter {
            name: "missing".into(),
        },
    };
    definition.nodes = vec![RecipeNode::ForEach {
        role: "cast".into(),
        items: "empty".into(),
        nodes: vec![RecipeNode::Layer {
            layer: Box::new(invalid),
        }],
    }];
    let mut request = request();
    request.content.items.insert("empty".into(), vec![]);
    assert!(
        compile(&definition, &request)
            .unwrap_err()
            .to_string()
            .contains("unknown parameter")
    );
    let valid = layer();
    if let RecipeNode::ForEach { nodes, .. } = &mut definition.nodes[0] {
        *nodes = vec![
            RecipeNode::Layer {
                layer: Box::new(valid.clone()),
            },
            RecipeNode::Layer {
                layer: Box::new(valid),
            },
        ];
    }
    assert!(
        compile(&definition, &request)
            .unwrap_err()
            .to_string()
            .contains("duplicate sibling role")
    );
}

#[test]
fn dormant_static_nonfinite_values_cannot_be_hidden_by_json_null_conversion() {
    for amount in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut definition = definition();
        let mut dormant = layer();
        dormant.effects = vec![rve_scene::Effect::Grain {
            amount,
            seed: 0,
            hold_frames: 1,
            clock: rve_scene::EffectClock::Owner,
            chromatic: false,
        }];
        definition.nodes = vec![RecipeNode::ForEach {
            role: "dormant".into(),
            items: "empty".into(),
            nodes: vec![RecipeNode::Layer {
                layer: Box::new(dormant),
            }],
        }];
        let mut request = request();
        request.content.items.insert("empty".into(), vec![]);
        // The current collection emits zero layers, but the source still must survive JSON.
        let error = compile(&definition, &request).unwrap_err();
        assert!(matches!(error, RecipeError::Invalid { ref path, .. } if path == "definition"));
        assert!(error.to_string().contains("canonical JSON"));
    }
}

#[test]
fn request_nonfinite_values_reject_and_valid_optional_nulls_preserve_source_identity() {
    let definition = definition();
    for channel in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut request = request();
        request.theme.get_mut("primary").unwrap()[0] = channel;
        assert!(
            matches!(compile(&definition, &request), Err(RecipeError::Invalid { ref path, .. }) if path == "request")
        );
    }
    let expected = compile(&definition, &request()).unwrap();
    let mut request_json = serde_json::to_value(request()).unwrap();
    request_json["audio"] = json!(null);
    request_json["output"] = json!(null);
    let mut definition_json = serde_json::to_value(&definition).unwrap();
    definition_json["nodes"][0]["layer"]["mask"] = json!(null);
    definition_json["nodes"][0]["layer"]["gradient"] = json!(null);
    let request = parse_request(&serde_json::to_vec(&request_json).unwrap()).unwrap();
    let definition = parse_definition(&serde_json::to_vec(&definition_json).unwrap()).unwrap();
    assert_eq!(compile(&definition, &request).unwrap(), expected);
}

#[test]
fn text_review_diagnostic_reports_authored_leaf_window_without_ancestor_visibility_claims() {
    let mut definition = definition();
    let mut text = layer();
    text.content = RecipeContent::Text {
        text: TextExpr::Literal {
            value: "Review".into(),
        },
        font: "sans".into(),
        size: number(10.0),
        max_width: number(14.0),
    };
    text.animations.clear();
    definition.nodes = vec![RecipeNode::Group {
        role: "short".into(),
        transform: RecipeTransform::default(),
        window: RecipeWindow {
            start: FrameExpr::Frame { frame: 10 },
            end: Some(FrameExpr::Frame { frame: 12 }),
        },
        animations: vec![],
        nodes: vec![RecipeNode::Layer {
            layer: Box::new(text),
        }],
    }];
    let mut request = request();
    request.fonts = vec![rve_scene::FontAsset {
        id: "sans".into(),
        path: "assets/fonts/NotoSans-Regular.ttf".into(),
        family: "Noto Sans".into(),
    }];
    let result = compile(&definition, &request).unwrap();
    assert_eq!(
        result.diagnostics,
        vec![RecipeDiagnostic::TextRequiresReview {
            member_id: "r.signal.short.hero".into(),
            characters: 6,
            authored_window_frames: 30,
        }]
    );
    let diagnostic = serde_json::to_value(&result.diagnostics[0]).unwrap();
    assert_eq!(diagnostic["authored_window_frames"], 30);
    assert!(diagnostic.get("visible_frames").is_none());
}

#[test]
fn long_semantic_names_hash_stably_without_truncation() {
    let mut definition = definition();
    if let RecipeNode::Layer { layer } = &mut definition.nodes[0] {
        layer.role = "r".repeat(128);
    }
    let mut request = request();
    request.instance_id = "i".repeat(128);
    let first = compile(&definition, &request).unwrap();
    let second = compile(&definition, &request).unwrap();
    assert!(first.scene.layers[0].id.starts_with("r.h."));
    assert!(first.scene.layers[0].id.len() <= 128);
    assert_eq!(first, second);
}

#[test]
fn source_schema_and_parser_reject_unknown_fields_and_wrong_particle_variants() {
    assert!(serde_json::from_value::<NumberExpr>(json!({"type":"ordinal","junk":1})).is_err());
    assert!(
        serde_json::from_value::<RecipeContent>(
            json!({"type":"particles","content":{"type":"rect","width":1,"height":1}})
        )
        .is_err()
    );
    let mut value = serde_json::to_value(definition()).unwrap();
    value["shell"] = json!("do not execute");
    assert!(parse_definition(&serde_json::to_vec(&value).unwrap()).is_err());
    let schema = definition_schema();
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(request_schema()["additionalProperties"], false);
}

#[test]
fn source_and_direct_ast_budgets_fail_before_serialization_or_expansion() {
    assert!(matches!(
        parse_request(&vec![b' '; MAX_SOURCE_BYTES + 1]),
        Err(RecipeError::Limit {
            resource: "source bytes",
            ..
        })
    ));
    let mut definition = definition();
    definition.nodes = vec![definition.nodes[0].clone(); 4097];
    assert!(matches!(
        compile(&definition, &request()),
        Err(RecipeError::Limit {
            resource: "AST nodes",
            ..
        })
    ));
    let mut nested = number(1.0);
    for _ in 0..33 {
        nested = NumberExpr::Add {
            left: Box::new(nested),
            right: Box::new(number(0.0)),
        };
    }
    let mut definition = super::tests::definition();
    if let RecipeNode::Layer { layer } = &mut definition.nodes[0] {
        layer.transform.x = nested;
    }
    assert!(matches!(
        compile(&definition, &request()),
        Err(RecipeError::Limit {
            resource: "AST depth",
            ..
        })
    ));
}

#[test]
fn malformed_numbers_parameters_items_and_unsupported_primitives_reject() {
    let definition = definition();
    let mut request = request();
    request.parameters.insert("radius".into(), f64::NAN);
    assert!(compile(&definition, &request).is_err());
    request.parameters.insert("radius".into(), 0.0);
    assert!(compile(&definition, &request).is_err());
    request.parameters.clear();
    let duplicate = request.content.items["points"][0].clone();
    request
        .content
        .items
        .get_mut("points")
        .unwrap()
        .push(duplicate);
    assert!(compile(&definition, &request).is_err());
    for capability in [
        Capability::Native3d,
        Capability::AudioEnvelopeDriver,
        Capability::LineBoil,
        Capability::Camera2d5,
        Capability::Rigs,
        Capability::BrushPaint,
        Capability::AlphaOutline,
        Capability::PixelSampling,
        Capability::PaletteCycle,
        Capability::GlyphDistanceField,
    ] {
        let mut definition = definition.clone();
        definition.required_capabilities = vec![capability];
        assert!(compile(&definition, &super::tests::request()).is_err());
    }
    assert!(runtime_capabilities().contains(&Capability::Rigs));
    assert!(!supported_capabilities().contains(&Capability::Rigs));
    // Scene11 exposes held vector geometry without widening compiler1's frozen Scene10 syntax.
    assert!(runtime_capabilities().contains(&Capability::LineBoil));
    assert!(!supported_capabilities().contains(&Capability::LineBoil));
    // Scene12 runtime primitives remain unavailable in the frozen authoring1 compiler syntax.
    for capability in [
        Capability::AlphaOutline,
        Capability::PixelSampling,
        Capability::PaletteCycle,
    ] {
        assert!(runtime_capabilities().contains(&capability));
        assert!(!supported_capabilities().contains(&capability));
    }
    // New runtime primitives do not grant Source1 authoring syntax.
    assert_eq!(runtime_capabilities().len(), 26);
    assert!(runtime_capabilities().contains(&Capability::BrushPaint));
    assert!(runtime_capabilities().contains(&Capability::GlyphDistanceField));
    assert_eq!(supported_capabilities().len(), 16);
    assert!(!supported_capabilities().contains(&Capability::BrushPaint));
    assert!(!supported_capabilities().contains(&Capability::GlyphDistanceField));
    for capability in [Capability::Native3d, Capability::AudioEnvelopeDriver] {
        assert!(runtime_capabilities().contains(&capability));
        assert!(!supported_capabilities().contains(&capability));
    }
}

#[test]
fn scene14_brush_and_glyph_primitives_do_not_promote_full_recipes_or_unbuilt_primitives() {
    use catalogue::{Availability, VerificationState};
    let catalogue = catalogue::catalogue_v2().unwrap();
    assert_eq!(catalogue.revision, "2026-10-31.1");
    assert_eq!(catalogue.capabilities.len(), 27);
    for capability in [
        Capability::BrushPaint,
        Capability::GlyphDistanceField,
        Capability::Native3d,
        Capability::AudioEnvelopeDriver,
    ] {
        let record = catalogue
            .capabilities
            .iter()
            .find(|record| record.id == capability)
            .unwrap();
        assert_eq!(record.availability, Availability::Implemented);
        assert!(!record.compiler_available);
    }
    let record = catalogue
        .capabilities
        .iter()
        .find(|record| record.id == Capability::ProceduralTexture)
        .unwrap();
    assert_eq!(record.availability, Availability::Planned);
    assert!(!record.compiler_available);
    // Primitive availability must not imply that a complete style recipe has been built.
    for id in ["native-3d", "aurora-glass", "karaoke"] {
        let entry = catalogue
            .styles
            .iter()
            .find(|entry| entry.id == id)
            .unwrap();
        assert!(entry.missing_capabilities.is_empty());
        assert_eq!(entry.status.availability, Availability::Planned);
        assert!(entry.recipe.is_none());
        assert_eq!(
            entry.status.runtime_verified.state,
            VerificationState::Pending
        );
        assert_eq!(entry.status.benchmarked.state, VerificationState::Pending);
        assert_eq!(
            entry.status.human_reviewed.state,
            VerificationState::Pending
        );
    }
    let painterly = catalogue
        .styles
        .iter()
        .find(|entry| entry.id == "painterly-animation")
        .unwrap();
    let liquid = catalogue
        .styles
        .iter()
        .find(|entry| entry.id == "liquid-motion")
        .unwrap();
    for (entry, capability, revision) in [
        (painterly, Capability::BrushPaint, 3),
        (liquid, Capability::GlyphDistanceField, 2),
    ] {
        assert_eq!(entry.revision, revision);
        assert!(entry.required_capabilities.contains(&capability));
        assert!(entry.missing_capabilities.is_empty());
        // An available backend subset does not supply a callable or accepted full style recipe.
        assert_eq!(entry.status.availability, Availability::Planned);
        assert!(entry.recipe.is_none());
        assert!(entry.minimum_scene_version.is_none());
        assert!(entry.aspect_ratios.verified.is_empty());
        for verification in [
            &entry.status.runtime_verified,
            &entry.status.benchmarked,
            &entry.status.human_reviewed,
        ] {
            assert_eq!(verification.state, VerificationState::Pending);
            assert!(verification.evidence.is_empty());
        }
    }
    // A successful existing Source1 recipe must still compile to the independently frozen Scene10.
    assert_eq!(
        compile(&definition(), &request())
            .unwrap()
            .scene
            .schema_version,
        10
    );
}

#[test]
fn typed_track_duplicate_properties_and_item_scope_are_validated() {
    let mut definition = definition();
    if let RecipeNode::Layer { layer } = &mut definition.nodes[0] {
        layer.animations.push(RecipeTrack {
            property: Property::X,
            keyframes: vec![RecipeKeyframe {
                at: FrameExpr::Frame { frame: 0 },
                value: number(1.0),
                easing: Default::default(),
            }],
        });
    }
    assert!(
        compile(&definition, &request())
            .unwrap_err()
            .to_string()
            .contains("unique properties")
    );
    let mut definition = super::tests::definition();
    if let RecipeNode::Layer { layer } = &mut definition.nodes[0] {
        layer.transform.x = NumberExpr::Ordinal {};
    }
    assert!(
        compile(&definition, &request())
            .unwrap_err()
            .to_string()
            .contains("item scope")
    );
}

#[test]
fn map_rejects_overflowing_spans_and_preserves_exact_authored_endpoints() {
    let mut definition = definition();
    let replace = |definition: &mut RecipeDefinition, expression: NumberExpr| {
        if let RecipeNode::Layer { layer } = &mut definition.nodes[0] {
            layer.transform.x = expression;
        }
    };
    replace(
        &mut definition,
        NumberExpr::Map {
            value: Box::new(number(0.0)),
            input: [-f64::MAX, f64::MAX],
            output: [0.0, 1.0],
            clamp: false,
        },
    );
    assert!(
        compile(&definition, &request())
            .unwrap_err()
            .to_string()
            .contains("increasing input domain")
    );
    replace(
        &mut definition,
        NumberExpr::Map {
            value: Box::new(number(0.5)),
            input: [0.0, 1.0],
            output: [-f64::MAX, f64::MAX],
            clamp: false,
        },
    );
    assert!(compile(&definition, &request()).is_err());
    replace(
        &mut definition,
        NumberExpr::Map {
            value: Box::new(number(1.0)),
            input: [0.0, 1.0],
            output: [-1e16, -1.0],
            clamp: false,
        },
    );
    assert_eq!(
        compile(&definition, &request()).unwrap().scene.layers[0]
            .transform
            .x,
        -1.0
    );
    replace(
        &mut definition,
        NumberExpr::Map {
            value: Box::new(number(2.0)),
            input: [0.0, 1.0],
            output: [-1e16, -1.0],
            clamp: true,
        },
    );
    assert_eq!(
        compile(&definition, &request()).unwrap().scene.layers[0]
            .transform
            .x,
        -1.0
    );
}

#[test]
fn standalone_current_scene_recomposes_with_frozen_receipt_and_rejects_edits() {
    let original_definition = definition();
    let original_request = request();
    let original = compile(&original_definition, &original_request).unwrap();
    let current = rve_scene::migrate_to_v35(&original.scene).unwrap();
    let mut changed = original_request.clone();
    changed.parameters.insert("radius".into(), 7.0);
    let prepare = |scene: &rve_scene::Scene| {
        prepare_recompose(
            &original_definition,
            &original_request,
            &original.receipt,
            scene,
            &original_definition,
            &changed,
        )
    };
    // Compiler1 still hashes its historical output; the complete current scene is verified.
    assert_eq!(original.scene.schema_version, 10);
    assert!(prepare(&current).is_ok());
    // Real projects reopen through the current exact-number parser.
    let persisted = rve_scene::parse_scene_bytes(&serde_json::to_vec(&current).unwrap()).unwrap();
    assert!(prepare(&persisted).is_ok());
    let mut tampered = current.clone();
    tampered.name.push('!');
    assert!(matches!(
        prepare(&tampered),
        Err(RecomposeError::SceneModified)
    ));
    let mut newer_content = current;
    newer_content.layers[0].transform.anchor = Some([2.0, 3.0]);
    assert!(matches!(
        prepare(&newer_content),
        Err(RecomposeError::SceneModified)
    ));
}

#[test]
fn recompose_preserves_manual_edits_and_checks_the_full_source_receipt() {
    let original_definition = definition();
    let original_request = request();
    let original = compile(&original_definition, &original_request).unwrap();
    let mut next = original_request.clone();
    next.parameters.insert("radius".into(), 7.0);
    let prepare = |receipt: &RecipeReceipt, scene: &rve_scene::Scene, request: &RecipeRequest| {
        prepare_recompose(
            &original_definition,
            &original_request,
            receipt,
            scene,
            &original_definition,
            request,
        )
    };
    let updated = prepare(&original.receipt, &original.scene, &next).unwrap();
    assert_eq!(
        updated.scene.layers[0].content,
        Content::Circle { radius: 7.0 }
    );
    assert_eq!(updated.scene.layers[0].id, original.scene.layers[0].id);
    // A new revision of the same recipe can be prepared without changing identity.
    let mut revised_definition = original_definition.clone();
    revised_definition.revision += 1;
    let mut revised_request = next.clone();
    revised_request.recipe.revision += 1;
    assert!(
        prepare_recompose(
            &original_definition,
            &original_request,
            &original.receipt,
            &original.scene,
            &revised_definition,
            &revised_request,
        )
        .is_ok()
    );
    let mut edited = original.scene.clone();
    edited.name = "Human edit".into();
    assert!(matches!(
        prepare(&original.receipt, &edited, &next),
        Err(RecomposeError::SceneModified)
    ));
    // Equality alone treats signed zero as equal, while canonical scene bytes do not.
    let mut signed_zero = original.scene.clone();
    signed_zero.background[0] = -0.0;
    assert!(matches!(
        prepare(&original.receipt, &signed_zero, &next),
        Err(RecomposeError::SceneModified)
    ));
    let mut nonfinite = original.scene.clone();
    nonfinite.layers[0].transform.x = f64::NAN;
    assert!(matches!(
        prepare(&original.receipt, &nonfinite, &next),
        Err(RecomposeError::SceneModified)
    ));
    let mut forged = original.receipt.clone();
    forged.bindings.clear();
    assert!(matches!(
        prepare(&forged, &original.scene, &next),
        Err(RecomposeError::ReceiptMismatch)
    ));
    // Even unused source content is part of the receipt's source identity.
    let mut different_source = original_request.clone();
    different_source
        .content
        .text
        .insert("unused".into(), "changed".into());
    assert!(matches!(
        prepare_recompose(
            &original_definition,
            &different_source,
            &original.receipt,
            &original.scene,
            &original_definition,
            &next
        ),
        Err(RecomposeError::ReceiptMismatch)
    ));
    let mut identity = next.clone();
    identity.instance_id = "different".into();
    assert!(matches!(
        prepare(&original.receipt, &original.scene, &identity),
        Err(RecomposeError::IdentityChanged)
    ));
    // A failed preparation never mutates either the captured scene or source request.
    assert_eq!(
        original.scene,
        compile(&original_definition, &original_request)
            .unwrap()
            .scene
    );
}

#[test]
fn combined_vector_and_liquid_timing_is_atomic_and_recomposable() {
    let mut definition = parse_definition(include_bytes!(
        "../../../../presets/recipes/liquid-study-v1.json"
    ))
    .unwrap();
    let mut vector_layer = definition
        .nodes
        .iter()
        .find_map(|node| match node {
            RecipeNode::Layer { layer } if layer.role == "flow" => Some(layer.clone()),
            _ => None,
        })
        .unwrap();
    vector_layer.role = "trace".into();
    vector_layer.content = RecipeContent::Vector { shape: serde_json::from_value(json!({
        "source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[10,0]}]}},
        "fill":false,"stroke":{"width":1},"reveal":{"keyframes":[
            {"frame":0,"range":{"start":0,"end":0}},{"frame":250,"range":{"start":0,"end":1}}]}
    })).unwrap() };
    definition.nodes.push(RecipeNode::Layer {
        layer: vector_layer,
    });
    let mut request = parse_request(include_bytes!(
        "../../../../examples/liquid-recipes/tidal-blob-timed.request.json"
    ))
    .unwrap();
    request
        .timeline
        .events
        .extend([("draw_start".into(), 10), ("draw_end".into(), 100)]);
    let vector = parse_timing_overlay(br#"{"timing_version":1,"bindings":[{"role_path":["trace"],"start":{"type":"event","name":"draw_start"},"end":{"type":"event","name":"draw_end"}}]}"#).unwrap();
    let liquid = LiquidTimingInput::V1(
        parse_liquid_timing_overlay(include_bytes!(
            "../../../../presets/recipes/liquid-study-timing-v1.json"
        ))
        .unwrap(),
    );
    let saved = definition.clone();
    // Neither overlay alone can repair both authored tracks for the shorter scene.
    assert!(compile_with_timing(&definition, &request, &vector).is_err());
    let LiquidTimingInput::V1(ref liquid_v1) = liquid else {
        unreachable!()
    };
    assert!(compile_with_liquid_timing(&definition, &request, liquid_v1).is_err());
    let combined = compile_with_combined_timing(&definition, &request, &vector, &liquid).unwrap();
    assert_eq!(definition, saved);
    let trace = combined
        .result
        .scene
        .layers
        .iter()
        .find(|layer| layer.id.ends_with(".trace"))
        .unwrap();
    let Content::Vector { shape } = &trace.content else {
        unreachable!()
    };
    assert_eq!(shape.reveal.as_ref().unwrap().keyframes[1].frame, 100);
    let mut equivalent_vector = vector.clone();
    equivalent_vector.bindings[0].start = FrameExpr::Frame { frame: 10 };
    let equivalent =
        compile_with_combined_timing(&definition, &request, &equivalent_vector, &liquid).unwrap();
    assert_eq!(combined.result.scene, equivalent.result.scene);
    assert_ne!(combined.timing_source_hash, equivalent.timing_source_hash);
    let boil: BoilOverlay = serde_json::from_value(json!({"overlay_version":1,"bindings":[{"member_path":["trace"],
        "geometry":{"source_boil":{"path_id":"trace","drawing_rate_hz":{"numerator":12,"denominator":1},
            "amplitude":[0.5,0.5],"seed":11,"point_ids":["start","end"]}}}]})).unwrap();
    let all = compile_with_boil_and_timing(
        &definition,
        &request,
        &boil,
        TimingSource::Combined(&vector, &liquid),
    )
    .unwrap();
    let all_equivalent = compile_with_boil_and_timing(
        &definition,
        &request,
        &boil,
        TimingSource::Combined(&equivalent_vector, &liquid),
    )
    .unwrap();
    assert_eq!(all.scene, all_equivalent.scene);
    // Equivalent resolved timing must still bind the original caller-supplied source.
    assert_ne!(all.timing_source_hash, all_equivalent.timing_source_hash);
    assert_ne!(all.overlay_source_hash, all_equivalent.overlay_source_hash);
    assert!(
        all.scene
            .layers
            .iter()
            .find(|layer| layer.id.ends_with(".trace"))
            .unwrap()
            .geometry
            .is_some()
    );
    let mut equivalent_liquid = liquid_v1.clone();
    equivalent_liquid.bindings[0].frames[1] = FrameExpr::Frame { frame: 55 };
    let same_liquid = LiquidTimingInput::V1(equivalent_liquid);
    let alternative =
        compile_with_combined_timing(&definition, &request, &vector, &same_liquid).unwrap();
    assert_eq!(combined.result.scene, alternative.result.scene);
    assert_ne!(combined.timing_source_hash, alternative.timing_source_hash);
    let mut next = request.clone();
    next.timeline.events.insert("gather".into(), 65);
    let direct = compile_with_combined_timing(&definition, &next, &vector, &liquid).unwrap();
    let old = || FlexibleRecomposeInput {
        definition: &definition,
        request: &request,
        timing: TimingSource::Combined(&vector, &liquid),
    };
    let replacement = || FlexibleRecomposeInput {
        definition: &definition,
        request: &next,
        timing: TimingSource::Combined(&vector, &liquid),
    };
    let prepared = prepare_recompose_flexible(
        old(),
        &combined.result.receipt,
        Some(&combined.timing_source_hash),
        &combined.result.scene,
        replacement(),
    )
    .unwrap();
    assert_eq!(prepared.result, direct.result);
    assert!(matches!(
        prepare_recompose_flexible(
            old(),
            &combined.result.receipt,
            Some(&equivalent.timing_source_hash),
            &combined.result.scene,
            replacement()
        ),
        Err(RecomposeError::TimingSourceMismatch)
    ));
    let mut bad_vector = vector.clone();
    bad_vector.bindings[0].role_path = vec!["flow".into()];
    assert!(compile_with_combined_timing(&definition, &request, &bad_vector, &liquid).is_err());
    let mut v2_request = parse_request(include_bytes!(
        "../../../../examples/liquid-recipes/tidal-independent.request.json"
    ))
    .unwrap();
    v2_request
        .timeline
        .events
        .extend([("draw_start".into(), 10), ("draw_end".into(), 100)]);
    let liquid_v2 = parse_liquid_timing_input(include_bytes!(
        "../../../../presets/recipes/liquid-study-independent-timing-v2.json"
    ))
    .unwrap();
    let combined_v2 =
        compile_with_combined_timing(&definition, &v2_request, &vector, &liquid_v2).unwrap();
    let boil_v2 = compile_with_boil_and_timing(
        &definition,
        &v2_request,
        &boil,
        TimingSource::Combined(&vector, &liquid_v2),
    )
    .unwrap();
    assert_eq!(boil_v2.scene.schema_version, 11);
    assert!(boil_v2.timing_source_hash.is_some());
    let field = combined_v2
        .result
        .scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::LiquidField { field } => Some(field),
            _ => None,
        })
        .unwrap();
    assert_eq!(field.blobs[0].animations[0].keyframes[1].frame, 45);
    assert_eq!(field.blobs[2].animations[1].keyframes[1].frame, 100);
    let LiquidTimingInput::V2(ref v2) = liquid_v2 else {
        unreachable!()
    };
    let standalone_v2 = compile_with_liquid_timing_v2(&definition, &v2_request, v2).unwrap();
    let switched = prepare_recompose_flexible(
        old(),
        &combined.result.receipt,
        Some(&combined.timing_source_hash),
        &combined.result.scene,
        FlexibleRecomposeInput {
            definition: &definition,
            request: &v2_request,
            timing: TimingSource::LiquidV2(v2),
        },
    )
    .unwrap();
    assert_eq!(switched.result, standalone_v2.result);
}

#[test]
fn liquid_timing_v2_targets_individual_blob_properties_and_recomposes_v1() {
    let definition = parse_definition(include_bytes!(
        "../../../../presets/recipes/liquid-study-v1.json"
    ))
    .unwrap();
    let mut request = parse_request(include_bytes!(
        "../../../../examples/liquid-recipes/tidal.request.json"
    ))
    .unwrap();
    request.timeline.events.extend([
        ("first".into(), 40),
        ("second".into(), 80),
        ("third".into(), 140),
    ]);
    let overlay = parse_liquid_timing_overlay_v2(br#"{"timing_version":2,"bindings":[{"role_path":["flow"],"blob_index":0,"property":"x","frames":[{"type":"frame","frame":0},{"type":"event","name":"first"},{"type":"event","name":"second"},{"type":"event","name":"third"}]}]}"#).unwrap();
    let plain = compile(&definition, &request).unwrap();
    let timed = compile_with_liquid_timing_v2(&definition, &request, &overlay).unwrap();
    let field = |scene: &rve_scene::Scene| match &scene
        .layers
        .iter()
        .find(|layer| matches!(layer.content, Content::LiquidField { .. }))
        .unwrap()
        .content
    {
        Content::LiquidField { field } => field.clone(),
        _ => unreachable!(),
    };
    let original = field(&plain.scene);
    let changed = field(&timed.result.scene);
    assert_eq!(
        changed.blobs[0].animations[0]
            .keyframes
            .iter()
            .map(|key| key.frame)
            .collect::<Vec<_>>(),
        vec![0, 40, 80, 140]
    );
    // Every other blob and property retains its complete original track.
    assert_eq!(
        original.blobs[0].animations[1],
        changed.blobs[0].animations[1]
    );
    assert_eq!(&original.blobs[1..], &changed.blobs[1..]);
    for (a, b) in original.blobs[0].animations[0]
        .keyframes
        .iter()
        .zip(&changed.blobs[0].animations[0].keyframes)
    {
        assert_eq!(a.value, b.value);
        assert_eq!(a.easing, b.easing);
    }
    let mut bad = overlay.clone();
    bad.bindings[0].blob_index = 31;
    assert!(compile_with_liquid_timing_v2(&definition, &request, &bad).is_err());
    bad = overlay.clone();
    bad.bindings[0].property = rve_scene::LiquidProperty::Radius;
    assert!(compile_with_liquid_timing_v2(&definition, &request, &bad).is_err());
    bad = overlay.clone();
    bad.bindings.push(bad.bindings[0].clone());
    assert!(compile_with_liquid_timing_v2(&definition, &request, &bad).is_err());
    bad = overlay.clone();
    bad.bindings[0].frames[1] = FrameExpr::Frame { frame: 0 };
    assert!(compile_with_liquid_timing_v2(&definition, &request, &bad).is_err());
    assert!(parse_liquid_timing_input(br#"{"timing_version":3,"bindings":[]}"#).is_err());
    let v1 = parse_liquid_timing_overlay(include_bytes!(
        "../../../../presets/recipes/liquid-study-timing-v1.json"
    ))
    .unwrap();
    request.timeline.events.extend([
        ("gather".into(), 55),
        ("hold".into(), 100),
        ("release".into(), 150),
    ]);
    let old = compile_with_liquid_timing(&definition, &request, &v1).unwrap();
    let replacement = compile_with_liquid_timing_v2(&definition, &request, &overlay).unwrap();
    let prepared = prepare_recompose_flexible(
        FlexibleRecomposeInput {
            definition: &definition,
            request: &request,
            timing: TimingSource::Liquid(&v1),
        },
        &old.result.receipt,
        Some(&old.timing_source_hash),
        &old.result.scene,
        FlexibleRecomposeInput {
            definition: &definition,
            request: &request,
            timing: TimingSource::LiquidV2(&overlay),
        },
    )
    .unwrap();
    assert_eq!(prepared.result, replacement.result);
    assert_eq!(
        prepared.timing_source_hash.as_deref(),
        Some(replacement.timing_source_hash.as_str())
    );
}

#[test]
fn liquid_timing_overlay_retimes_blob_tracks_without_mutating_frozen_sources() {
    let definition = parse_definition(include_bytes!(
        "../../../../presets/recipes/liquid-study-v1.json"
    ))
    .unwrap();
    let mut request = parse_request(include_bytes!(
        "../../../../examples/liquid-recipes/tidal.request.json"
    ))
    .unwrap();
    request.timeline.duration_frames = 200;
    request.timeline.events.extend([
        ("gather".into(), 55),
        ("hold".into(), 100),
        ("release".into(), 150),
    ]);
    let overlay = parse_liquid_timing_overlay(br#"{"timing_version":1,"bindings":[{"role_path":["flow"],"frames":[{"type":"frame","frame":0},{"type":"event","name":"gather"},{"type":"event","name":"hold"},{"type":"event","name":"release"}]}]}"#).unwrap();
    let saved = definition.clone();
    assert!(compile(&definition, &request).is_err());
    let result = compile_with_liquid_timing(&definition, &request, &overlay).unwrap();
    let field = result
        .result
        .scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::LiquidField { field } => Some(field),
            _ => None,
        })
        .unwrap();
    // Every authored blob track receives the same resolved frames while retaining values and easing.
    for track in field.blobs.iter().flat_map(|blob| &blob.animations) {
        assert_eq!(
            track
                .keyframes
                .iter()
                .map(|key| key.frame)
                .collect::<Vec<_>>(),
            vec![0, 55, 100, 150]
        );
    }
    let original_field = definition
        .nodes
        .iter()
        .find_map(|node| match node {
            RecipeNode::Layer { layer } => match &layer.content {
                RecipeContent::LiquidField { field } => Some(field),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    for (old, new) in original_field.blobs.iter().zip(&field.blobs) {
        for (old_track, new_track) in old.animations.iter().zip(&new.animations) {
            for (old_key, new_key) in old_track.keyframes.iter().zip(&new_track.keyframes) {
                assert_eq!(old_key.value, new_key.value);
                assert_eq!(old_key.easing, new_key.easing);
            }
        }
    }
    assert_eq!(definition, saved);
    let mut changed = request.clone();
    changed.timeline.events.insert("gather".into(), 65);
    let second = compile_with_liquid_timing(&definition, &changed, &overlay).unwrap();
    assert_ne!(result.timing_source_hash, second.timing_source_hash);
    let mut same = overlay.clone();
    same.bindings[0].frames[1] = FrameExpr::Frame { frame: 55 };
    let equivalent = compile_with_liquid_timing(&definition, &request, &same).unwrap();
    assert_eq!(result.result.scene, equivalent.result.scene);
    assert_ne!(result.timing_source_hash, equivalent.timing_source_hash);
    let old = || FlexibleRecomposeInput {
        definition: &definition,
        request: &request,
        timing: TimingSource::Liquid(&overlay),
    };
    let next = || FlexibleRecomposeInput {
        definition: &definition,
        request: &changed,
        timing: TimingSource::Liquid(&overlay),
    };
    let recomposed = prepare_recompose_flexible(
        old(),
        &result.result.receipt,
        Some(&result.timing_source_hash),
        &result.result.scene,
        next(),
    )
    .unwrap();
    assert_eq!(recomposed.result, second.result);
    assert!(matches!(
        prepare_recompose_flexible(
            old(),
            &result.result.receipt,
            Some(&equivalent.timing_source_hash),
            &result.result.scene,
            next()
        ),
        Err(RecomposeError::TimingSourceMismatch)
    ));
    let mut edited = result.result.scene.clone();
    edited.name.push('!');
    assert!(matches!(
        prepare_recompose_flexible(
            old(),
            &result.result.receipt,
            Some(&result.timing_source_hash),
            &edited,
            next()
        ),
        Err(RecomposeError::SceneModified)
    ));
    let mut plain = request.clone();
    plain.timeline.duration_frames = 300;
    let to_plain = prepare_recompose_flexible(
        old(),
        &result.result.receipt,
        Some(&result.timing_source_hash),
        &result.result.scene,
        FlexibleRecomposeInput {
            definition: &definition,
            request: &plain,
            timing: TimingSource::None,
        },
    )
    .unwrap();
    assert!(to_plain.timing_source_hash.is_none());
    // A replacement can move from the existing vector overlay to the new liquid overlay.
    let mut vector_definition = definition.clone();
    let target = vector_definition
        .nodes
        .iter_mut()
        .find_map(|node| match node {
            RecipeNode::Layer { layer } if layer.role == "flow" => Some(layer),
            _ => None,
        })
        .unwrap();
    target.content = RecipeContent::Vector { shape: serde_json::from_value(json!({
        "source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[10,0]}]}},
        "fill":false,"stroke":{"width":1}
    })).unwrap() };
    let vector_overlay = parse_timing_overlay(br#"{"timing_version":1,"bindings":[{"role_path":["flow"],"start":{"type":"frame","frame":0},"end":{"type":"frame","frame":100}}]}"#).unwrap();
    let vector = compile_with_timing(&vector_definition, &request, &vector_overlay).unwrap();
    let crossed = prepare_recompose_flexible(
        FlexibleRecomposeInput {
            definition: &vector_definition,
            request: &request,
            timing: TimingSource::Vector(&vector_overlay),
        },
        &vector.result.receipt,
        Some(&vector.timing_source_hash),
        &vector.result.scene,
        old(),
    )
    .unwrap();
    assert_eq!(crossed.result, result.result);
    let mut invalid = overlay.clone();
    invalid.bindings[0].frames[1] = FrameExpr::Frame { frame: 0 };
    assert!(compile_with_liquid_timing(&definition, &request, &invalid).is_err());
    invalid = overlay.clone();
    invalid.bindings[0].frames.pop();
    assert!(compile_with_liquid_timing(&definition, &request, &invalid).is_err());
    invalid = overlay.clone();
    invalid.bindings[0].role_path = vec!["title".into()];
    assert!(compile_with_liquid_timing(&definition, &request, &invalid).is_err());
    invalid = overlay.clone();
    invalid.bindings.push(invalid.bindings[0].clone());
    assert!(compile_with_liquid_timing(&definition, &request, &invalid).is_err());
    assert!(
        parse_liquid_timing_overlay(br#"{"timing_version":1,"bindings":[],"extra":true}"#).is_err()
    );
}

#[test]
fn independent_timing_overlay_binds_events_without_changing_frozen_source() {
    let mut definition = definition();
    let RecipeNode::Layer { layer } = &mut definition.nodes[0] else {
        unreachable!()
    };
    layer.content = RecipeContent::Vector { shape: serde_json::from_value(json!({
        "source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[10,0]}]}},
        "fill":false,"stroke":{"width":1},"reveal":{"keyframes":[
            {"frame":0,"range":{"start":0,"end":0}},{"frame":10,"range":{"start":0,"end":1}}]}
    })).unwrap() };
    let mut request = request();
    request.timeline.events.insert("draw_start".into(), 4);
    request.timeline.events.insert("draw_end".into(), 20);
    let overlay = parse_timing_overlay(br#"{"timing_version":1,"bindings":[{"role_path":["hero"],"start":{"type":"event","name":"draw_start"},"end":{"type":"event","name":"draw_end"}}]}"#).unwrap();
    let before = compile(&definition, &request).unwrap();
    let timed = compile_with_timing(&definition, &request, &overlay).unwrap();
    // Overlay may replace a template reveal outside a shorter requested duration.
    let mut long_template = definition.clone();
    let RecipeNode::Layer { layer } = &mut long_template.nodes[0] else {
        unreachable!()
    };
    let RecipeContent::Vector { shape } = &mut layer.content else {
        unreachable!()
    };
    shape.reveal.as_mut().unwrap().keyframes[1].frame = 99;
    assert!(compile(&long_template, &request).is_err());
    assert!(compile_with_timing(&long_template, &request, &overlay).is_ok());
    let Content::Vector { shape } = &timed.result.scene.layers[0].content else {
        unreachable!()
    };
    let keys = &shape.reveal.as_ref().unwrap().keyframes;
    assert_eq!((keys[0].frame, keys[1].frame), (4, 20));
    assert_eq!(timed.result.scene.layers[0].id, before.scene.layers[0].id);
    assert_eq!(compile(&definition, &request).unwrap(), before);
    let mut next = request.clone();
    next.timeline.events.insert("draw_start".into(), 8);
    next.timeline.events.insert("draw_end".into(), 25);
    let second = compile_with_timing(&definition, &next, &overlay).unwrap();
    let Content::Vector { shape } = &second.result.scene.layers[0].content else {
        unreachable!()
    };
    assert_eq!(
        (
            shape.reveal.as_ref().unwrap().keyframes[0].frame,
            shape.reveal.as_ref().unwrap().keyframes[1].frame
        ),
        (8, 25)
    );
    assert_ne!(timed.timing_source_hash, second.timing_source_hash);
    // Source identity changes even when a different expression resolves to the same frame.
    let mut equivalent = overlay.clone();
    equivalent.bindings[0].start = FrameExpr::Frame { frame: 4 };
    let same = compile_with_timing(&definition, &request, &equivalent).unwrap();
    assert_eq!(same.result.scene, timed.result.scene);
    assert_ne!(same.timing_source_hash, timed.timing_source_hash);
    assert_eq!(same.result.receipt, timed.result.receipt);
    let original = || RecomposeInput {
        definition: &definition,
        request: &request,
        timing: Some(&overlay),
    };
    let updated = || RecomposeInput {
        definition: &definition,
        request: &next,
        timing: Some(&overlay),
    };
    let prepared = prepare_recompose_with_timing(
        original(),
        &timed.result.receipt,
        Some(&timed.timing_source_hash),
        &timed.result.scene,
        updated(),
    )
    .unwrap();
    assert_eq!(prepared.result.scene, second.result.scene);
    assert_eq!(
        prepared.timing_source_hash.as_deref(),
        Some(second.timing_source_hash.as_str())
    );
    // Equivalent resolved keys do not authorize a different timing source identity.
    let wrong = RecomposeInput {
        definition: &definition,
        request: &request,
        timing: Some(&equivalent),
    };
    assert!(matches!(
        prepare_recompose_with_timing(
            wrong,
            &timed.result.receipt,
            Some(&timed.timing_source_hash),
            &timed.result.scene,
            updated()
        ),
        Err(RecomposeError::TimingSourceMismatch)
    ));
    assert!(matches!(
        prepare_recompose_with_timing(
            original(),
            &timed.result.receipt,
            None,
            &timed.result.scene,
            updated()
        ),
        Err(RecomposeError::TimingSourceMismatch)
    ));
    let mut edited = timed.result.scene.clone();
    edited.name = "manual edit".into();
    assert!(matches!(
        prepare_recompose_with_timing(
            original(),
            &timed.result.receipt,
            Some(&timed.timing_source_hash),
            &edited,
            updated()
        ),
        Err(RecomposeError::SceneModified)
    ));
    // Explicit transitions between the existing untimed and timed forms stay possible.
    let plain = || RecomposeInput {
        definition: &definition,
        request: &request,
        timing: None,
    };
    let to_timed =
        prepare_recompose_with_timing(plain(), &before.receipt, None, &before.scene, original())
            .unwrap();
    assert_eq!(to_timed.result.scene, timed.result.scene);
    let to_plain = prepare_recompose_with_timing(
        original(),
        &timed.result.receipt,
        Some(&timed.timing_source_hash),
        &timed.result.scene,
        plain(),
    )
    .unwrap();
    assert_eq!(to_plain.result.scene, before.scene);
    assert!(to_plain.timing_source_hash.is_none());
    let mut duplicate = overlay.clone();
    duplicate.bindings.push(duplicate.bindings[0].clone());
    assert!(compile_with_timing(&definition, &request, &duplicate).is_err());
    let mut bad = overlay.clone();
    bad.bindings[0].role_path = vec!["missing".into()];
    assert!(compile_with_timing(&definition, &request, &bad).is_err());
    bad.bindings[0].role_path = vec!["hero".into()];
    bad.bindings[0].end = FrameExpr::Frame { frame: 30 };
    assert!(compile_with_timing(&definition, &request, &bad).is_err());
    assert!(
        parse_timing_overlay(br#"{"timing_version":1,"bindings":[],"unexpected":true}"#).is_err()
    );
}

#[test]
fn timing_overlay_targets_definition_roles_even_for_empty_repeats() {
    let mut definition = definition();
    let RecipeNode::Layer { layer } = &mut definition.nodes[0] else {
        unreachable!()
    };
    layer.content = RecipeContent::Vector { shape: serde_json::from_value(json!({
        "source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[10,0]}]}},
        "fill":false,"stroke":{"width":1}
    })).unwrap() };
    let child = std::mem::take(&mut definition.nodes);
    definition.nodes = vec![RecipeNode::ForEach {
        role: "copies".into(),
        items: "empty".into(),
        nodes: child,
    }];
    let mut request = request();
    request.content.items.insert("empty".into(), vec![]);
    let overlay = parse_timing_overlay(br#"{"timing_version":1,"bindings":[{"role_path":["copies","hero"],"start":{"type":"frame","frame":1},"end":{"type":"frame","frame":9}}]}"#).unwrap();
    let result = compile_with_timing(&definition, &request, &overlay).unwrap();
    assert!(result.result.scene.layers.is_empty());
    // Invalid targets in a dormant branch are still rejected before any expansion.
    let mut bad = overlay;
    bad.bindings[0].role_path[1] = "missing".into();
    assert!(compile_with_timing(&definition, &request, &bad).is_err());
}
