//! Independent fixtures pin the original source bytes and compiler output at the V1 boundary.
use super::*;

#[test]
fn pinned_v1_corpus_retains_canonical_sources_and_scene10_receipts() {
    // These external authored fixtures exercise content, charts, groups, tracks, themes and scene seeds.
    for (definition, request) in [
        (
            include_bytes!("../../../../presets/recipes/signal-workshop-v1.json").as_slice(),
            include_bytes!("../../../../examples/style-recipes/signal-solar.request.json")
                .as_slice(),
        ),
        (
            include_bytes!("../../../../presets/recipes/signal-workshop-v1.json").as_slice(),
            include_bytes!("../../../../examples/style-recipes/signal-river.request.json")
                .as_slice(),
        ),
        (
            include_bytes!("../../../../presets/recipes/modular-tempo-v1.json").as_slice(),
            include_bytes!("../../../../examples/style-recipes/poster-small.request.json")
                .as_slice(),
        ),
        (
            include_bytes!("../../../../presets/recipes/modular-tempo-v1.json").as_slice(),
            include_bytes!("../../../../examples/style-recipes/poster-river.request.json")
                .as_slice(),
        ),
    ] {
        let definition = parse_definition(definition).unwrap();
        let request = parse_request(request).unwrap();
        let result = compile(&definition, &request).unwrap();
        let observed = [
            blake3::hash(&serde_json::to_vec(&definition).unwrap())
                .to_hex()
                .to_string(),
            blake3::hash(&serde_json::to_vec(&request).unwrap())
                .to_hex()
                .to_string(),
            result.receipt.source_hash.clone(),
            result.receipt.generated_members_digest.clone(),
            blake3::hash(&serde_json::to_vec(&result).unwrap())
                .to_hex()
                .to_string(),
        ];
        // Captured against committed Scene11 before this boundary change; result covers seeds/IDs/diagnostics.
        let expected = match request.instance_id.as_str() {
            "solar" => [
                "147af98769dae1c834c4dfdf989fd12bacba33034b5fb41fbbf57feed54d56fb",
                "f25f85724c33864a7ad60763ee09e3dc620afa79175d4f5848eb9db3b12324cf",
                "4b2cb025bd1b1dea6ee3a11628926e3f129dd648265c6a8c7d74976cc7534643",
                "0d791ac2c43a3aac528bd9f4414c90168e13869828a571c356c92b0f9571984c",
                "005143c5bdde897ceb1ada4e90178da3d1c09c64d37fa43c1ff0a51b99a04101",
            ],
            "river" => [
                "147af98769dae1c834c4dfdf989fd12bacba33034b5fb41fbbf57feed54d56fb",
                "5d5482cf2f243f39444167258bb76d055f8658f8ee3be755c25223bad0e1156a",
                "a1a0da5e8547ad0673152ef70e8f76eb78218b14c19afd8425d4d394ccb4c360",
                "48a8c9dd965eb5b53d0976346a79369893d010f80de0d4a591bfc184e6e4fdb4",
                "441352a67711a9ca4df5613759a3503756bdeafdb26cb4e26fc23db3789a8f64",
            ],
            "small" => [
                "1c7cfc3943926630d05039f7835921404be9ff6b208d50510c12b15a9cacabb0",
                "b44223a8e9a0eb215ccf6db859a5d9b8df83feb10e2f5cf7e0e2dde73865fbd5",
                "bd51a02e7f3074aff7659eb0f198b8918df5724458d41d0b540e3a60882a1330",
                "527900abde1d4d12627d534586b47ee4444abfb9c60367040dd42bd93c93533f",
                "e75709010513f82870eb4af54278fc52db08eff590004d4eea2acf6c89d23300",
            ],
            "patterns" => [
                "1c7cfc3943926630d05039f7835921404be9ff6b208d50510c12b15a9cacabb0",
                "278bfb614cacbfac5d822dc507fe1f0f499885de4fe917691d86399629ad0933",
                "fe0edc2cd4922f93e4ae12069178e4e33e2d953fa21643d72be133fc52b26c1b",
                "eae21a53b4aee726ad77142d0229631d6a105e5c1d65824fdb15638c864b02df",
                "ee20e93ddfe04724138751fae46333011a42e88a274e152d47fc4ab4062e61be",
            ],
            _ => unreachable!("fixed independent fixture"),
        };
        assert_eq!(observed, expected);
        assert_eq!(result.scene.schema_version, 10);
    }
}

fn layer_json() -> serde_json::Value {
    serde_json::json!({"role":"hero","content":{"type":"circle","radius":{"type":"literal","value":1}},"color":{"type":"literal","value":[1,0,0,1]}})
}

fn definition_json(layer: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"authoring_version":1,"id":"boundary","revision":1,"name":"Frozen boundary","description":"Compatibility fixture","background":{"type":"literal","value":[0,0,0,0]},"nodes":[{"type":"layer","layer":layer}]})
}

fn request_json() -> serde_json::Value {
    serde_json::json!({"authoring_version":1,"recipe":{"id":"boundary","revision":1},"instance_id":"frozen","name":"Boundary","canvas":{"width":16,"height":16,"fps":{"numerator":30,"denominator":1}},"timeline":{"duration_frames":30},"theme":{}})
}

fn assert_rejects<T: serde::de::DeserializeOwned>(value: &serde_json::Value) {
    // Neither public Serde entry point may bypass the frozen graph, even outside a root.
    let bytes = serde_json::to_vec(value).unwrap();
    assert!(
        serde_json::from_slice::<T>(&bytes).is_err(),
        "accepted {value}"
    );
    assert!(
        serde_json::from_value::<T>(value.clone()).is_err(),
        "accepted {value}"
    );
}

fn reject_layer(layer: serde_json::Value) {
    assert_rejects::<RecipeLayer>(&layer);
    let definition = definition_json(layer.clone());
    assert_rejects::<RecipeDefinition>(&definition);
    assert!(parse_definition(&serde_json::to_vec(&definition).unwrap()).is_err());
    // An empty repeat must retain exactly the same wire boundary as an instantiated layer.
    let mut dormant = definition_json(layer);
    dormant["nodes"] = serde_json::json!([{"type":"for_each","role":"empty","items":"empty","nodes":dormant["nodes"].clone()}]);
    assert_rejects::<RecipeDefinition>(&dormant);
    assert!(parse_definition(&serde_json::to_vec(&dormant).unwrap()).is_err());
}

#[test]
fn direct_public_serde_rejects_future_content_effect_and_asset_syntax_recursively() {
    use serde_json::json;
    for future_content in [
        json!({"type":"scene3d"}),
        json!({"type":"indexed_pixel"}),
        json!({"type":"brush_paint"}),
        json!({"type":"glyph_field","field":{"glyph":{"text":"B","font":"sans","size":12,
            "max_width":32,"alpha_threshold":128,"texel_size":1,"distance_range":12},
            "blobs":[],"operation":"union","smoothness":0,"soft_edge":1}}),
    ] {
        assert_rejects::<RecipeContent>(&future_content);
        let mut layer = layer_json();
        layer["mask"] = json!({"content":future_content});
        reject_layer(layer);
    }
    for forbidden in [json!(null), json!(0), json!({}), json!([])] {
        for target in ["geometry", "camera", "rig"] {
            let mut layer = layer_json();
            layer[target] = forbidden.clone();
            reject_layer(layer);
        }
        let mut layer = layer_json();
        layer["mask"] = json!({"content":{"type":"circle","radius":1,"geometry":forbidden}});
        reject_layer(layer);
    }
    for effect in [
        json!({"type":"alpha_outline","width":0}),
        json!({"type":"blur","sigma":0,"future":null}),
        json!({"type":"kernel","kernel":"x","parameters":[],"future":[]}),
    ] {
        let mut layer = layer_json();
        layer["effects"] = json!([effect]);
        reject_layer(layer);
    }
    for asset in [
        json!({"id":"image","path":"image.png","kind":"indexed_image"}),
        json!({"id":"image","path":"image.png","kind":"png","palette":null}),
    ] {
        let mut request = request_json();
        request["assets"] = json!([asset]);
        assert_rejects::<RecipeRequest>(&request);
        assert!(parse_request(&serde_json::to_vec(&request).unwrap()).is_err());
    }
}

#[test]
fn nested_vector_tracks_easing_and_motion_routes_remain_strict() {
    use serde_json::json;
    for shape in [
        json!({"source":{"type":"inline","path":{"commands":[{"type":"close","future":null}]}}}),
        json!({"source":{"type":"inline","path":{"commands":[],"future":null}}}),
        json!({"source":{"type":"svg_path","asset":"a","path_id":"p","future":null}}),
        json!({"source":{"type":"inline","path":{"commands":[]}},"reveal":{"keyframes":[{"frame":0,"range":{"start":0,"end":1},"easing":{"type":"linear","future":null}}]}}),
        json!({"source":{"type":"inline","path":{"commands":[]}},"morph":{"target":{"type":"inline","path":{"commands":[]}},"keyframes":[{"frame":0,"progress":0,"future":null}]}}),
        json!({"source":{"type":"inline","path":{"commands":[]}},"stroke":{"width":1,"future":null}}),
        json!({"source":{"type":"inline","path":{"commands":[]}},"geometry":null}),
    ] {
        let content = json!({"type":"vector","shape":shape});
        assert_rejects::<RecipeContent>(&content);
        let mut layer = layer_json();
        layer["content"] = content;
        reject_layer(layer);
    }
    for easing in ["linear", "step", "elastic", "bounce"] {
        let key = json!({"at":{"type":"frame","frame":0},"value":{"type":"literal","value":1},"easing":{"type":easing,"future":null}});
        assert_rejects::<RecipeKeyframe>(&key);
        let track = json!({"property":"x","keyframes":[key]});
        assert_rejects::<RecipeTrack>(&track);
        let mut layer = layer_json();
        layer["animations"] = json!([track]);
        reject_layer(layer);
    }
    for (field, value) in [
        (
            "mask",
            json!({"content":{"type":"circle","radius":1},"animations":[{"property":"x","keyframes":[{"frame":0,"value":0,"easing":{"type":"linear","future":null}}]}]}),
        ),
        (
            "text_motion",
            json!({"unit":"shaped_cluster","tracks":[{"property":"x","keyframes":[{"frame":0,"value":0,"easing":{"type":"linear","future":null}}]}]}),
        ),
        (
            "depth",
            json!({"keyframes":[{"frame":0,"value":0,"future":null}]}),
        ),
        (
            "motion_path",
            json!({"path":{"segments":[],"transform":{"matrix":[1,0,0,1,0,0],"future":null}},"start_frame":0,"end_frame":1}),
        ),
        (
            "karaoke",
            json!({"clock":{"type":"root_audio_word_cues","future":null},"bindings":[],"mode":"step","before_color":[0,0,0,0],"active_color":[0,0,0,0],"after_color":[0,0,0,0]}),
        ),
        (
            "backdrop",
            json!({"sigma":0,"tint":[0,0,0,0],"refraction":{"amplitude_px":[0,0],"cell_size_px":1,"future":null}}),
        ),
    ] {
        let mut layer = layer_json();
        layer[field] = value;
        reject_layer(layer);
    }
}

#[test]
fn request_output_audio_canvas_and_direct_leaf_routes_remain_strict() {
    use serde_json::json;
    for output in [
        json!({"dither":{"type":"ordered_bayer8","future":null}}),
        json!({"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":0,"denominator":1,"future":null}}}),
        json!({"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":0,"denominator":1},"future":null}}),
        json!({"pixel_sampling":null}),
    ] {
        let mut request = request_json();
        request["output"] = output;
        assert_rejects::<RecipeRequest>(&request);
        assert!(parse_request(&serde_json::to_vec(&request).unwrap()).is_err());
    }
    let canvas =
        json!({"width":16,"height":16,"fps":{"numerator":30,"denominator":1,"future":null}});
    assert_rejects::<RecipeCanvas>(&canvas);
    let mut request = request_json();
    request["canvas"] = canvas;
    assert_rejects::<RecipeRequest>(&request);
    for audio in [
        json!({"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"envelope":null}),
        json!({"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"a.wav","future":null}],"tracks":[]}),
        json!({"sample_rate":48000,"channels":1,"assets":[],"tracks":[{"id":"a","asset":"a","start_frame":0,"end_frame":1,"source_end_sample":null,"channel_map":[[1]],"future":null}]}),
        json!({"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[{"text":"a","start_sample":0,"end_sample":1,"future":null}]}),
    ] {
        let mut request = request_json();
        request["audio"] = audio;
        assert_rejects::<RecipeRequest>(&request);
        assert!(parse_request(&serde_json::to_vec(&request).unwrap()).is_err());
    }
}

#[test]
fn structural_duplicates_reject_while_user_map_last_value_behavior_is_preserved() {
    // Serde's existing map behavior and exact u64 frames are independent of source DTO evolution.
    let mut request = request_json();
    request["timeline"]["duration_frames"] = serde_json::json!(u64::MAX);
    let text = serde_json::to_string(&request).unwrap();
    let text = text.replacen(
        "\"theme\":{}",
        "\"theme\":{\"token\":[0,0,0,0],\"token\":[1,0,0,1]}",
        1,
    );
    let decoded = parse_request(text.as_bytes()).unwrap();
    assert_eq!(decoded.theme["token"], [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(decoded.timeline.duration_frames, u64::MAX);
    let duplicate = text.replacen(
        "\"authoring_version\":1",
        "\"authoring_version\":1,\"authoring_version\":1",
        1,
    );
    assert!(parse_request(duplicate.as_bytes()).is_err());
    assert!(serde_json::from_str::<RecipeRequest>(&duplicate).is_err());
    let duplicate = r#"{"at":{"type":"frame","frame":0},"value":{"type":"literal","value":1},"easing":{"type":"spring","mass":1,"mass":1,"stiffness":1,"damping":1,"initial_velocity":0}}"#;
    assert!(serde_json::from_str::<RecipeKeyframe>(duplicate).is_err());
}

#[test]
fn direct_rust_large_vector_and_audio_data_hit_bounded_source_writer() {
    use rve_scene::vector::{PathCommand, VectorPath};
    let request: RecipeRequest = serde_json::from_value(request_json()).unwrap();
    let mut definition: RecipeDefinition =
        serde_json::from_value(definition_json(layer_json())).unwrap();
    let RecipeNode::Layer { layer } = &mut definition.nodes[0] else {
        unreachable!()
    };
    // This live graph already exists; projection must stream until the cap without cloning it.
    layer.content = RecipeContent::Vector {
        shape: rve_scene::VectorShape {
            source: rve_scene::VectorSource::Inline {
                path: VectorPath {
                    commands: vec![PathCommand::Close {}; 200_000],
                    fill_rule: Default::default(),
                },
            },
            fill: true,
            stroke: None,
            reveal: None,
            morph: None,
        },
    };
    assert!(
        matches!(compile(&definition, &request), Err(RecipeError::Limit {resource:"definition bytes",limit}) if limit == MAX_SOURCE_BYTES as u128)
    );
    let definition: RecipeDefinition =
        serde_json::from_value(definition_json(layer_json())).unwrap();
    let mut request = request;
    request.audio = Some(rve_scene::AudioTimeline {
        sample_rate: 48000,
        channels: 1,
        assets: vec![],
        word_cues: vec![],
        tracks: vec![rve_scene::AudioTrack {
            id: "a".into(),
            asset: "a".into(),
            start_frame: 0,
            end_frame: 1,
            source_start_sample: 0,
            source_end_sample: None,
            playback_rate: None,
            transition: None,
            gain: 1.0,
            fade_in_samples: 0,
            fade_out_samples: 0,
            looped: false,
            channel_map: vec![vec![1.0; 300_000]],
        }],
    });
    assert!(
        matches!(compile(&definition, &request), Err(RecipeError::Limit {resource:"request bytes",limit}) if limit == MAX_SOURCE_BYTES as u128)
    );
}

#[test]
fn nested_live_nonfinite_state_is_rejected_in_used_and_dormant_branches() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for dormant in [false, true] {
            let mut definition: RecipeDefinition =
                serde_json::from_value(definition_json(layer_json())).unwrap();
            let RecipeNode::Layer { layer } = &mut definition.nodes[0] else {
                unreachable!()
            };
            layer.mask = Some(rve_scene::Mask {
                content: rve_scene::Content::LiquidField {
                    field: rve_scene::LiquidField {
                        blobs: vec![],
                        smoothness: value,
                        soft_edge: 0.0,
                    },
                },
                transform: Default::default(),
                animations: vec![],
                invert: false,
            });
            let mut request: RecipeRequest = serde_json::from_value(request_json()).unwrap();
            if dormant {
                definition.nodes = vec![RecipeNode::ForEach {
                    role: "dormant".into(),
                    items: "empty".into(),
                    nodes: definition.nodes,
                }];
                request.content.items.insert("empty".into(), vec![]);
            }
            assert!(
                matches!(compile(&definition, &request), Err(RecipeError::Invalid {ref path,..}) if path == "definition")
            );
        }
    }
}

fn assert_v1_live_layer_rejection(layer: &RecipeLayer, feature: &str) {
    let error = serde_json::to_vec(layer).unwrap_err();
    assert!(error.to_string().contains(feature), "{error}");
    for dormant in [false, true] {
        let mut definition: RecipeDefinition =
            serde_json::from_value(definition_json(layer_json())).unwrap();
        definition.nodes = vec![RecipeNode::Layer {
            layer: Box::new(layer.clone()),
        }];
        let mut request: RecipeRequest = serde_json::from_value(request_json()).unwrap();
        if dormant {
            // Expansion would visit no layer, but canonical source admission must still reject it.
            definition.nodes = vec![RecipeNode::ForEach {
                role: "dormant".into(),
                items: "empty".into(),
                nodes: definition.nodes,
            }];
            request.content.items.insert("empty".into(), vec![]);
        }
        let error = serde_json::to_vec(&definition).unwrap_err();
        assert!(error.to_string().contains(feature), "{error}");
        let error = compile(&definition, &request).unwrap_err();
        assert!(matches!(error, RecipeError::Json(_)), "{error}");
        assert!(error.to_string().contains(feature), "{error}");
    }
}

#[test]
fn scene13_brush_masks_reject_v1_recursively_even_when_deposition_is_identity() {
    for opacity in [0.0, 0.5] {
        let mut layer: RecipeLayer = serde_json::from_value(layer_json()).unwrap();
        let content: rve_scene::Content = serde_json::from_value(serde_json::json!({
            "type":"brush_stroke","stroke":{"source":{"type":"inline","path":{"commands":[
                {"type":"move","to":[1,1]},{"type":"line","to":[8,1]}]}},
                "width":2,"spacing":1,"opacity":opacity,
                "tip":{"aspect":1,"angle_deg":0,"hardness":1},
                "pigment_variation":0,"jitter":0,"grain":{"amount":0,"cell_size":1},"seed":0}}))
        .unwrap();
        layer.mask = Some(rve_scene::Mask {
            content,
            transform: Default::default(),
            animations: vec![],
            invert: false,
        });
        // Canonical authoring admission visits the live mask before dormant expansion is skipped.
        assert_v1_live_layer_rejection(&layer, "brush_stroke");
    }
}

#[test]
fn scene14_glyph_masks_reject_v1_recursively_even_when_the_source_is_empty() {
    for text in ["", "Bİ"] {
        for operation in ["union", "intersection"] {
            let mut layer: RecipeLayer = serde_json::from_value(layer_json()).unwrap();
            let content: rve_scene::Content = serde_json::from_value(serde_json::json!({
                "type":"glyph_field","field":{"glyph":{"text":text,"font":"sans","size":12,
                    "max_width":32,"alpha_threshold":128,"texel_size":1,"distance_range":12},
                    "blobs":[],"operation":operation,"smoothness":0,"soft_edge":1}}))
            .unwrap();
            layer.mask = Some(rve_scene::Mask {
                content,
                transform: Default::default(),
                animations: vec![],
                invert: false,
            });
            // Canonical admission must reject new live geometry before empty repeats are skipped.
            assert_v1_live_layer_rejection(&layer, "glyph_field");
        }
    }
}

#[test]
fn scene12_indexed_mask_values_cannot_enter_v1_through_direct_rust() {
    for palette in [
        rve_scene::IndexedPalette::Embedded { cycle: None },
        rve_scene::IndexedPalette::Override {
            palette: rve_scene::Palette {
                colors: vec![],
                cycle: None,
            },
        },
    ] {
        let mut layer: RecipeLayer = serde_json::from_value(layer_json()).unwrap();
        layer.mask = Some(rve_scene::Mask {
            content: rve_scene::Content::IndexedImage {
                asset: "original_indexed".into(),
                width: 1.0,
                height: 1.0,
                palette,
            },
            transform: Default::default(),
            animations: vec![],
            invert: false,
        });
        assert_v1_live_layer_rejection(&layer, "indexed_image");
    }
}

#[test]
fn scene12_effects_reject_v1_even_when_identity_empty_or_dormant() {
    use rve_scene::{Effect, OutlinePlacement, Palette, PaletteAlpha, SampleEdge};
    let cases = [
        (
            "pixel_grid",
            Effect::PixelGrid {
                cell_px: [1, 1],
                origin_px: [i32::MIN, i32::MAX],
                edge: SampleEdge::Transparent,
            },
        ),
        (
            "palette_quantize",
            Effect::PaletteQuantize {
                palette: Palette {
                    colors: vec![[255, 255, 255, 255]],
                    cycle: None,
                },
                alpha: PaletteAlpha::Preserve,
            },
        ),
        (
            "palette_quantize",
            Effect::PaletteQuantize {
                palette: Palette {
                    colors: vec![],
                    cycle: None,
                },
                alpha: PaletteAlpha::Binary { threshold: 0.5 },
            },
        ),
        (
            "alpha_outline",
            Effect::AlphaOutline {
                radius_px: 0,
                threshold: 0.5,
                color: [1.0, 0.0, 0.0, 1.0],
                placement: OutlinePlacement::Both,
            },
        ),
        (
            "alpha_outline",
            Effect::AlphaOutline {
                radius_px: 2,
                threshold: 0.5,
                color: [1.0, 0.0, 0.0, 0.0],
                placement: OutlinePlacement::Outside,
            },
        ),
    ];
    for (feature, effect) in cases {
        let mut layer: RecipeLayer = serde_json::from_value(layer_json()).unwrap();
        layer.effects.push(effect);
        assert_v1_live_layer_rejection(&layer, feature);
    }
}

#[test]
fn scene12_output_rejects_every_some_but_none_preserves_v1_bytes() {
    let mut value = request_json();
    value["output"] = serde_json::json!({});
    let mut request: RecipeRequest = serde_json::from_value(value).unwrap();
    let output = request.output.as_mut().unwrap();
    // Consuming conversion supplies only exact absence for the newly added live field.
    assert!(output.pixel_canvas.is_none());
    let bytes = serde_json::to_vec(&request).unwrap();
    assert_eq!(serialized_fixture_field(&bytes, "output"), b"{}");
    assert_eq!(parse_request(&bytes).unwrap(), request);
    for canvas in [
        rve_scene::PixelCanvas {
            cell_px: [1, 1],
            palette: rve_scene::Palette {
                colors: vec![[0, 0, 0, 255]],
                cycle: None,
            },
            alpha_threshold: 0.5,
        },
        rve_scene::PixelCanvas {
            cell_px: [0, 0],
            palette: rve_scene::Palette {
                colors: vec![],
                cycle: None,
            },
            alpha_threshold: 0.0,
        },
    ] {
        request.output.as_mut().unwrap().pixel_canvas = Some(canvas);
        let error = serde_json::to_vec(&request).unwrap_err();
        assert!(error.to_string().contains("pixel_canvas"), "{error}");
        for dormant in [false, true] {
            let mut definition: RecipeDefinition =
                serde_json::from_value(definition_json(layer_json())).unwrap();
            if dormant {
                definition.nodes = vec![RecipeNode::ForEach {
                    role: "dormant".into(),
                    items: "empty".into(),
                    nodes: definition.nodes,
                }];
                request.content.items.insert("empty".into(), vec![]);
            }
            let error = compile(&definition, &request).unwrap_err();
            assert!(matches!(error, RecipeError::Json(_)), "{error}");
            assert!(error.to_string().contains("pixel_canvas"), "{error}");
        }
    }
}

#[test]
fn scene12_runtime_wire_syntax_does_not_widen_any_v1_source_entry() {
    use serde_json::json;
    for value in [json!(null), json!({}), json!({"source":"nearest"})] {
        let mut layer = layer_json();
        layer["sampling"] = value;
        reject_layer(layer);
    }
    for content in [
        json!({"type":"indexed_image","asset":"p","width":1,"height":1}),
        json!({"type":"indexed_image","asset":"p","width":1,"height":1,"palette":{"type":"override","palette":{"colors":[]}}}),
    ] {
        let mut layer = layer_json();
        layer["mask"] = json!({"content":content});
        reject_layer(layer);
        assert_rejects::<RecipeContent>(&content);
    }
    for effect in [
        json!({"type":"pixel_grid","cell_px":[1,1]}),
        json!({"type":"palette_quantize","palette":{"colors":[[0,0,0,255]]}}),
        json!({"type":"alpha_outline","radius_px":0,"color":[0,0,0,0]}),
    ] {
        // Confirm these are current live DTOs before testing the separate frozen syntax boundary.
        serde_json::from_value::<rve_scene::Effect>(effect.clone()).unwrap();
        let mut layer = layer_json();
        layer["effects"] = json!([effect]);
        reject_layer(layer);
    }
    for canvas in [
        json!(null),
        json!({}),
        json!({"cell_px":[1,1],"palette":{"colors":[[0,0,0,255]]}}),
    ] {
        let mut request = request_json();
        request["output"] = json!({"pixel_canvas":canvas});
        assert_rejects::<RecipeRequest>(&request);
        assert!(parse_request(&serde_json::to_vec(&request).unwrap()).is_err());
    }
}

fn assert_frozen_leaf_schema<T: schemars::JsonSchema>(name: &str, published: &serde_json::Value) {
    let mut generated = serde_json::to_value(schemars::schema_for!(T)).unwrap();
    // A leaf root's self-reference is `#`; rebase it to its published definition position.
    fn rebase_self(value: &mut serde_json::Value, name: &str) {
        match value {
            serde_json::Value::Object(object) => {
                if object.get("$ref").and_then(serde_json::Value::as_str) == Some("#") {
                    object.insert(
                        "$ref".into(),
                        serde_json::Value::String(format!("#/$defs/{name}")),
                    );
                }
                for value in object.values_mut() {
                    rebase_self(value, name);
                }
            }
            serde_json::Value::Array(array) => {
                for value in array {
                    rebase_self(value, name);
                }
            }
            _ => {}
        }
    }
    rebase_self(&mut generated, name);
    let object = generated.as_object_mut().unwrap();
    object.remove("$schema");
    object.remove("title");
    if let Some(serde_json::Value::Object(definitions)) = object.remove("$defs") {
        for (key, value) in definitions {
            assert_eq!(
                value, published[&key],
                "changed descendant schema {key} of {name}"
            );
        }
    }
    assert_eq!(generated, published[name], "changed public leaf {name}");
}

#[test]
fn direct_public_schema_roots_and_every_source_leaf_match_published_contracts() {
    let definition: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../schema/recipe-definition-v1.schema.json"
    ))
    .unwrap();
    let request: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../schema/recipe-request-v1.schema.json"
    ))
    .unwrap();
    assert_eq!(
        serde_json::to_value(schemars::schema_for!(RecipeDefinition)).unwrap(),
        definition
    );
    assert_eq!(
        serde_json::to_value(schemars::schema_for!(RecipeRequest)).unwrap(),
        request
    );
    let mut definitions = definition["$defs"].as_object().unwrap().clone();
    definitions.extend(request["$defs"].as_object().unwrap().clone());
    let definitions = serde_json::Value::Object(definitions);
    macro_rules! check { ($($name:ident),* $(,)?) => { $(assert_frozen_leaf_schema::<$name>(stringify!($name), &definitions);)* }; }
    // Public leaf schema generation must remain frozen independently of the convenience root APIs.
    check!(
        Capability,
        RecipeRef,
        NumberParameter,
        RecipeCanvas,
        RecipeTimeline,
        RecipeItem,
        RecipeContentInputs,
        CanvasAxis,
        NumberExpr,
        ColorExpr,
        TextExpr,
        FrameExpr,
        RecipeWindow,
        RecipeTransform,
        RecipeKeyframe,
        RecipeTrack,
        RecipeContent,
        RecipeLayer,
        RecipeRect,
        RecipeNode
    );
}

fn serialized_fixture_field<'a>(bytes: &'a [u8], field: &str) -> &'a [u8] {
    // Inspect the generated root object without reordering bytes or confusing nested names.
    let mut prefix = serde_json::to_vec(field).unwrap();
    prefix.push(b':');
    let (mut depth, mut quoted, mut escaped, mut start) = (0_usize, false, false, None);
    for (index, &byte) in bytes.iter().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        if depth == 1 {
            if let Some(start) = start {
                if byte == b',' || byte == b'}' {
                    return &bytes[start..index];
                }
            } else if byte == b'"' && bytes[index..].starts_with(&prefix) {
                start = Some(index + prefix.len());
            }
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            _ => {}
        }
    }
    panic!("fixture root field must exist: {field}");
}

#[test]
fn borrowed_projection_preserves_existing_live_subtree_serialization() {
    use serde_json::json;
    // The unchanged live Serde implementations independently check the hand-written V1 projection.
    let mut layer: RecipeLayer = serde_json::from_value(layer_json()).unwrap();
    layer.effects = serde_json::from_value(json!([
        {"type":"blur","sigma":0},
        {"type":"glow","sigma":1,"color":[1,0,0,1]},
        {"type":"drop_shadow","offset":[1,2],"sigma":2,"color":[0,0,0,1]},
        {"type":"bloom","threshold":0.5,"knee":0.25,"sigma":3,"intensity":2},
        {"type":"grain","amount":0.1,"seed":7,"hold_frames":3,"clock":"layer","chromatic":true},
        {"type":"displacement","amplitude_px":[1,-2],"cell_size_px":8,"edge":"clamp"},
        {"type":"kernel","kernel":"fixture","parameters":[0.5,-1],"seed":9}
    ]))
    .unwrap();
    layer.gradient = Some(serde_json::from_value(json!({"type":"radial","center":[1,2],"radius":3,"stops":[{"offset":0,"color":[0,0,0,0]},{"offset":1,"color":[1,1,1,1]}]})).unwrap());
    layer.motion_path = Some(serde_json::from_value(json!({"path":{"segments":[{"type":"line","start":[0,0],"end":[1,1]},{"type":"cubic_bezier","start":[1,1],"control1":[1,2],"control2":[2,2],"end":[3,3]}]},"start_frame":1,"end_frame":9,"easing":{"type":"spring","mass":1,"stiffness":2,"damping":3,"initial_velocity":4},"orient_to_path":true})).unwrap());
    layer.depth = Some(
        serde_json::from_value(
            json!({"z":2,"keyframes":[{"frame":1,"value":3,"easing":{"type":"bounce"}}]}),
        )
        .unwrap(),
    );
    layer.text_motion = Some(serde_json::from_value(json!({"unit":"shaped_cluster","order":"visual_right_to_left","anchor":"ink_center","start_frame":1,"stagger_frames":2,"tracks":[{"property":"rotation_degrees","keyframes":[{"frame":1,"value":2,"easing":{"type":"elastic"}}]}]})).unwrap());
    layer.karaoke = Some(serde_json::from_value(json!({"clock":{"type":"root_audio_word_cues"},"bindings":[{"cue_index":1,"byte_start":2,"byte_end":3}],"mode":"cluster_sweep","before_color":[0,0,0,0],"active_color":[1,0,0,1],"after_color":[1,1,1,1]})).unwrap());
    layer.backdrop = Some(serde_json::from_value(json!({"sigma":1,"tint":[1,0,0,1],"refraction":{"amplitude_px":[2,3],"cell_size_px":4}})).unwrap());
    let projected = serde_json::to_value(&layer).unwrap();
    macro_rules! check {
        ($owner:ident, $projected:ident, $($field:ident),* $(,)?) => {{
            let serialized = serde_json::to_vec(&$owner).unwrap();
            $(
                assert_eq!(
                    $projected[stringify!($field)],
                    serde_json::to_value(&$owner.$field).unwrap(),
                    "changed live subtree {}", stringify!($field)
                );
                // Canonical source hashes depend on field order, not just parsed JSON equality.
                assert_eq!(
                    serialized_fixture_field(&serialized, stringify!($field)),
                    serde_json::to_vec(&$owner.$field).unwrap().as_slice(),
                    "changed live subtree bytes {}", stringify!($field)
                );
            )*
        }};
    }
    check!(
        layer,
        projected,
        effects,
        gradient,
        motion_path,
        depth,
        text_motion,
        karaoke,
        backdrop
    );
    for content in [
        json!({"type":"liquid_field","field":{"blobs":[{"center":[1,2],"radius":3,"animations":[{"property":"radius","keyframes":[{"frame":1,"value":2,"easing":{"type":"step"}}]}]}],"smoothness":4,"soft_edge":5}}),
        json!({"type":"composition","composition":"local"}),
        json!({"type":"rect","width":1,"height":2}),
        json!({"type":"circle","radius":3}),
        json!({"type":"text","text":"original","font":"font","size":4,"max_width":5}),
        json!({"type":"svg","asset":"svg","width":6,"height":7}),
        json!({"type":"image","asset":"png","width":8,"height":9}),
        json!({"type":"particles","emitter":{"seed":11,"start_frame":0,"interval_frames":1,"burst_count":1,"lifetime_frames":2,"emissions":null,"origin":[0,0],"position_spread":[1,2],"velocity_min":[3,4],"velocity_max":[5,6],"acceleration":[7,8]},"radius":2}),
        json!({"type":"vector","shape":{"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[1,1]},{"type":"cubic","control1":[2,2],"control2":[3,3],"to":[4,4]},{"type":"close"}],"fill_rule":"even_odd"}},"fill":false,"stroke":{"width":2,"line_cap":"square","line_join":"bevel","miter_limit":3,"dash_array":[1,2],"dash_offset":-1},"reveal":{"keyframes":[{"frame":1,"range":{"start":0.1,"end":0.9}}]},"morph":{"target":{"type":"svg_path","asset":"svg","path_id":"target"},"keyframes":[{"frame":2,"progress":0.5,"easing":{"type":"cubic_bezier","x1":0.1,"y1":0.2,"x2":0.3,"y2":0.4}}]}}}),
    ] {
        layer.mask = Some(rve_scene::Mask {
            content: serde_json::from_value(content).unwrap(),
            transform: Default::default(),
            animations: vec![],
            invert: true,
        });
        let projected = serde_json::to_value(&layer).unwrap();
        check!(layer, projected, mask);
    }
    let mut request: RecipeRequest = serde_json::from_value(request_json()).unwrap();
    request.fonts =
        serde_json::from_value(json!([{"id":"font","path":"font.ttf","family":"Original"}]))
            .unwrap();
    request.assets = serde_json::from_value(json!([{"id":"svg","path":"art.svg","kind":"svg"},{"id":"png","path":"art.png","kind":"png"}])).unwrap();
    request.audio = Some(serde_json::from_value(json!({"sample_rate":48000,"channels":2,"assets":[{"id":"a","path":"a.wav"}],"tracks":[{"id":"track","asset":"a","start_frame":0,"end_frame":1,"source_start_sample":2,"source_end_sample":3,"gain":0.5,"fade_in_samples":4,"fade_out_samples":5,"loop":true,"channel_map":[[1,0],[0,1]]}],"word_cues":[{"text":"original","start_sample":6,"end_sample":7}]})).unwrap());
    request.output = Some(serde_json::from_value(json!({"dither":{"type":"ordered_bayer8"},"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":2}}})).unwrap());
    let projected = serde_json::to_value(&request).unwrap();
    check!(request, projected, canvas, fonts, assets, audio, output);
}
