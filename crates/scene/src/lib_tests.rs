use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Scene {
        Scene {
            font_scope: None,
            authoring: None,
            authoring_instances: vec![],
            schema_version: 1,
            name: "test".into(),
            width: 1920,
            height: 1080,
            fps: FrameRate::new(60, 1).unwrap(),
            duration_frames: 600,
            seed: 0,
            background: [0.0, 0.0, 0.0, 1.0],
            fonts: vec![],
            assets: vec![],
            audio: None,
            compositions: vec![],
            camera: None,
            rig: None,
            output: None,
            layers: vec![Layer {
                id: "shape".into(),
                content: Content::Circle { radius: 10.0 },
                color: [1.0; 4],
                transform: Transform::default(),
                animations: vec![],
                start_frame: 0,
                end_frame: None,
                gradient: None,
                mask: None,
                effects: vec![],
                timeline: None,
                motion_path: None,
                depth: None,
                text_motion: None,
                text_layout: None,
                karaoke: None,
                rig_attachment: None,
                rig_playback: None,
                backdrop: None,
                geometry: None,
                sampling: None,
                audio_driver: None,
                clip_clock: None,
            }],
        }
    }

    #[test]
    fn v3_keys_cannot_sneak_into_frozen_versions_and_migration_preserves_state() {
        for version in [1, 2] {
            let mut original = fixture();
            original.schema_version = version;
            for (pointer, key) in [
                ("", "audio"),
                ("/layers/0", "timeline"),
                ("/layers/0", "motion_path"),
            ] {
                let mut value = serde_json::to_value(&original).unwrap();
                value
                    .pointer_mut(pointer)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .insert(key.into(), serde_json::Value::Null);
                assert!(
                    serde_json::from_value::<Scene>(value).is_err(),
                    "v{version} {key}"
                );
            }
            let migrated = migrate_to_v3(&original).unwrap();
            assert_eq!(migrated.schema_version, 3);
            let mut restored = migrated.clone();
            restored.schema_version = version;
            assert_eq!(restored, original);
            assert_eq!(migrate_to_v3(&migrated).unwrap(), migrated);
            assert!(migrate_to_v2(&migrated).is_err());
        }
    }

    #[test]
    fn audio_floor_boundaries_active_work_and_utf8_cues_are_checked() {
        let mut scene = fixture();
        scene.schema_version = 3;
        scene.fps = FrameRate::new(60_000, 1_001).unwrap();
        scene.duration_frames = 60_000;
        scene.audio = Some(serde_json::from_value(serde_json::json!({"sample_rate":48000,"channels":1,
            "assets":[{"id":"voice","path":"voice.wav"}],"tracks":[
                {"id":"a","asset":"voice","start_frame":0,"end_frame":1,"channel_map":[[1]]},
                {"id":"b","asset":"voice","start_frame":1,"end_frame":2,"channel_map":[[1]]}],
            "word_cues":[{"text":"Türkçe","start_sample":0,"end_sample":800},{"text":"مرحبا","start_sample":800,"end_sample":1601}]})).unwrap());
        let limits = ResourceLimits {
            max_active_audio_tracks: 1,
            ..ResourceLimits::default()
        };
        assert!(scene.validate_with_limits(&limits).is_ok());
        assert_eq!(
            scene
                .audio
                .as_ref()
                .unwrap()
                .total_samples(scene.fps, scene.duration_frames)
                .unwrap(),
            48_048_000
        );
        scene.audio.as_mut().unwrap().tracks[0].end_frame = 2;
        assert!(
            scene
                .validate_with_limits(&limits)
                .unwrap_err()
                .iter()
                .any(|error| error.path == "audio.tracks")
        );
        scene.audio.as_mut().unwrap().word_cues[1].start_sample = 799;
        assert!(
            scene
                .validate()
                .unwrap_err()
                .iter()
                .any(|error| error.path == "audio.word_cues[1]")
        );
    }

    #[test]
    fn reversed_local_clock_can_use_keys_beyond_the_short_global_window() {
        let mut scene = fixture();
        scene.schema_version = 3;
        scene.duration_frames = 4;
        scene.layers[0].timeline = Some(serde_json::from_value(serde_json::json!({"stages":[{"mapping":{
            "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":10,"iterations":null,"direction":"reverse"},"stagger_index":0}]})).unwrap());
        scene.layers[0].animations = vec![Track {
            property: Property::X,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 0.0,
                    easing: Easing::Linear,
                },
                Keyframe {
                    frame: 9,
                    value: 9.0,
                    easing: Easing::Linear,
                },
            ],
        }];
        assert!(scene.validate().is_ok());
        assert_eq!(scene.layers[0].evaluated_transform(0).x, 9.0);
        assert_eq!(scene.layers[0].evaluated_transform(3).x, 6.0);
        assert!(!scene.layers[0].is_active(4, scene.duration_frames));
    }

    #[test]
    fn strict_objects_and_unsupported_versions() {
        let scene = fixture();
        assert!(scene.validate().is_ok());
        let mut value = serde_json::to_value(&scene).unwrap();
        value["effects"] = serde_json::json!([]);
        assert!(serde_json::from_value::<Scene>(value).is_err());
        let mut value = serde_json::to_value(&scene).unwrap();
        value["layers"][0]["content"]["unexpected"] = true.into();
        assert!(serde_json::from_value::<Scene>(value).is_err());
        for version in [0, SCHEMA_VERSION + 1] {
            let mut versioned = scene.clone();
            versioned.schema_version = version;
            assert_eq!(versioned.validate().unwrap_err()[0].path, "schema_version");
            assert!(
                serde_json::from_value::<Scene>(serde_json::to_value(&versioned).unwrap()).is_err()
            );
        }
    }

    #[test]
    fn rejects_bad_paths_duplicates_and_tracks() {
        for path in [
            "../font.ttf",
            "/font.ttf",
            "C:/font.ttf",
            "a\\font.ttf",
            "a/../font.ttf",
            "a//font.ttf",
            "https://example/font.ttf",
            "a/./font.ttf",
        ] {
            assert!(!safe_relative_path(path), "{path}");
        }
        assert!(safe_relative_path("fonts/NotoSans.ttf"));
        let mut scene = fixture();
        scene.layers.push(scene.layers[0].clone());
        scene.layers[0].animations.push(Track {
            property: Property::Opacity,
            keyframes: vec![
                Keyframe {
                    frame: 4,
                    value: 2.0,
                    easing: Easing::Linear,
                },
                Keyframe {
                    frame: 4,
                    value: 0.0,
                    easing: Easing::Linear,
                },
            ],
        });
        let errors = scene.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.message.contains("duplicate layer")));
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("strictly increasing"))
        );
        assert!(
            errors
                .iter()
                .any(|e| e.message.contains("opacity keyframe"))
        );
    }

    #[test]
    fn resource_limits_and_no_seconds_cap() {
        let mut scene = fixture();
        scene.width = 3840;
        scene.height = 2160;
        scene.duration_frames = u64::MAX;
        assert!(scene.validate().is_ok());
        let limits = ResourceLimits {
            max_pixels: 100,
            ..ResourceLimits::default()
        };
        assert!(scene.validate_with_limits(&limits).is_err());
        scene.layers[0].transform.x = f64::NAN;
        assert!(
            scene
                .validate()
                .unwrap_err()
                .iter()
                .any(|error| error.path.ends_with("transform.x"))
        );
    }

    #[test]
    fn font_references_and_input_defaults_are_explicit() {
        let mut scene = fixture();
        scene.layers[0].content = Content::Text {
            text: "مرحبا Türkçe e\u{301}".into(),
            font: "missing".into(),
            size: 48.0,
            max_width: 800.0,
        };
        assert!(
            scene
                .validate()
                .unwrap_err()
                .iter()
                .any(|error| error.path.ends_with("content.font"))
        );
        scene.fonts.push(FontAsset {
            id: "missing".into(),
            path: "fonts/example.ttf".into(),
            family: "Example".into(),
        });
        assert!(scene.validate().is_ok());
        let limits = ResourceLimits {
            max_text_bytes: 1,
            ..ResourceLimits::default()
        };
        assert!(scene.validate_with_limits(&limits).is_err());
        let mut value = serde_json::to_value(fixture()).unwrap();
        value.as_object_mut().unwrap().remove("seed");
        let layer = value["layers"][0].as_object_mut().unwrap();
        layer.remove("transform");
        layer.remove("animations");
        layer.remove("start_frame");
        layer.remove("end_frame");
        let decoded: Scene = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.seed, 0);
        assert_eq!(decoded.layers[0].transform, Transform::default());
        assert!(decoded.layers[0].animations.is_empty());
        assert_eq!(decoded.layers[0].end_frame, None);
    }

    #[test]
    fn opacity_overshoot_clamps_and_window_is_exclusive() {
        let mut scene = fixture();
        let layer = &mut scene.layers[0];
        layer.animations.push(Track {
            property: Property::Opacity,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 0.0,
                    easing: Easing::Elastic,
                },
                Keyframe {
                    frame: 60,
                    value: 1.0,
                    easing: Easing::Linear,
                },
            ],
        });
        assert!((0.0..=1.0).contains(&layer.evaluated_transform(8).opacity));
        assert!(layer.is_active(599, 600));
        assert!(!layer.is_active(600, 600));
    }

    #[test]
    fn schema_tracks_strictness_and_version() {
        let schema = schema_json();
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["properties"]["schema_version"]["const"],
            SCHEMA_VERSION
        );
    }

    #[test]
    fn all_nested_object_boundaries_reject_unknown_fields() {
        let mut scene = fixture();
        scene.fonts.push(FontAsset {
            id: "font".into(),
            path: "font.ttf".into(),
            family: "Example".into(),
        });
        scene.layers[0].animations.push(Track {
            property: Property::X,
            keyframes: vec![Keyframe {
                frame: 0,
                value: 0.0,
                easing: Easing::Linear,
            }],
        });
        let original = serde_json::to_value(scene).unwrap();
        for pointer in [
            "/fps",
            "/fonts/0",
            "/layers/0",
            "/layers/0/content",
            "/layers/0/transform",
            "/layers/0/animations/0",
            "/layers/0/animations/0/keyframes/0",
            "/layers/0/animations/0/keyframes/0/easing",
        ] {
            let mut mutated = original.clone();
            mutated
                .pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("unrecognized".into(), true.into());
            assert!(
                serde_json::from_value::<Scene>(mutated).is_err(),
                "{pointer}"
            );
        }
    }

    fn stops() -> Vec<GradientStop> {
        vec![
            GradientStop {
                offset: 0.0,
                color: [1.0, 0.0, 0.0, 0.0],
            },
            GradientStop {
                offset: 1.0,
                color: [0.0, 0.0, 1.0, 1.0],
            },
        ]
    }

    fn v2_fixture() -> Scene {
        let mut scene = fixture();
        scene.schema_version = 2;
        scene.width = 32;
        scene.height = 32;
        scene.assets = vec![
            Asset {
                id: "vector".into(),
                path: "assets/original.svg".into(),
                kind: AssetKind::Svg,
            },
            Asset {
                id: "raster".into(),
                path: "assets/original.png".into(),
                kind: AssetKind::Png,
            },
        ];
        let layer = &mut scene.layers[0];
        layer.content = Content::Svg {
            asset: "vector".into(),
            width: 32.0,
            height: 32.0,
        };
        layer.gradient = Some(Gradient::Linear {
            start: [0.0, 0.0],
            end: [32.0, 0.0],
            stops: stops(),
        });
        layer.mask = Some(Mask {
            content: Content::Image {
                asset: "raster".into(),
                width: 32.0,
                height: 32.0,
            },
            transform: Transform::default(),
            animations: vec![Track {
                property: Property::X,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        value: 0.0,
                        easing: Easing::Linear,
                    },
                    Keyframe {
                        frame: 10,
                        value: 10.0,
                        easing: Easing::Linear,
                    },
                ],
            }],
            invert: false,
        });
        layer.effects = vec![
            Effect::Blur { sigma: 1.0 },
            Effect::Glow {
                sigma: 2.0,
                color: [1.0; 4],
                intensity: 1.0,
            },
        ];
        scene
    }

    #[test]
    fn v1_rejects_every_new_wire_key_even_empty_or_null() {
        let original = serde_json::to_value(fixture()).unwrap();
        for value in [serde_json::json!([]), serde_json::Value::Null] {
            let mut changed = original.clone();
            changed["assets"] = value;
            assert!(serde_json::from_value::<Scene>(changed).is_err());
        }
        for (field, values) in [
            (
                "gradient",
                vec![
                    serde_json::Value::Null,
                    serde_json::json!({"type":"linear","start":[0,0],"end":[1,0],"stops":[]}),
                ],
            ),
            (
                "mask",
                vec![
                    serde_json::Value::Null,
                    serde_json::json!({"content":{"type":"circle","radius":1}}),
                ],
            ),
            (
                "effects",
                vec![serde_json::json!([]), serde_json::Value::Null],
            ),
        ] {
            for value in values {
                let mut changed = original.clone();
                changed["layers"][0][field] = value;
                assert!(serde_json::from_value::<Scene>(changed).is_err(), "{field}");
            }
        }
        for content in [
            serde_json::json!({"type":"svg","asset":"vector","width":1,"height":1}),
            serde_json::json!({"type":"image","asset":"raster","width":1,"height":1}),
        ] {
            let mut changed = original.clone();
            changed["layers"][0]["content"] = content;
            assert!(serde_json::from_value::<Scene>(changed).is_err());
        }
        assert!(original.get("assets").is_none());
        for field in ["gradient", "mask", "effects"] {
            assert!(original["layers"][0].get(field).is_none());
        }
        let roundtrip: Scene = serde_json::from_value(original).unwrap();
        assert_eq!(roundtrip, fixture());
        assert!(serde_json::from_str::<Scene>(r#"{"schema_version":1,"schema_version":2,"name":"x","width":1,"height":1,"fps":{"numerator":60,"denominator":1},"duration_frames":1,"background":[0,0,0,1],"fonts":[],"layers":[]}"#).is_err());
    }

    #[test]
    fn v2_roundtrip_defaults_and_all_new_boundaries_are_strict() {
        let scene = v2_fixture();
        assert!(scene.validate().is_ok());
        let original = serde_json::to_value(&scene).unwrap();
        assert_eq!(
            serde_json::from_value::<Scene>(original.clone()).unwrap(),
            scene
        );
        let mut unknown_kind = original.clone();
        unknown_kind["assets"][0]["kind"] = "jpeg".into();
        assert!(serde_json::from_value::<Scene>(unknown_kind).is_err());
        for pointer in [
            "/assets/0",
            "/layers/0/content",
            "/layers/0/gradient",
            "/layers/0/gradient/stops/0",
            "/layers/0/mask",
            "/layers/0/mask/content",
            "/layers/0/mask/transform",
            "/layers/0/mask/animations/0",
            "/layers/0/mask/animations/0/keyframes/0",
            "/layers/0/effects/0",
            "/layers/0/effects/1",
        ] {
            let mut changed = original.clone();
            changed
                .pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("unexpected".into(), true.into());
            assert!(
                serde_json::from_value::<Scene>(changed).is_err(),
                "{pointer}"
            );
        }
        let mask: Mask =
            serde_json::from_value(serde_json::json!({"content":{"type":"circle","radius":1}}))
                .unwrap();
        assert_eq!(mask.transform, Transform::default());
        assert!(mask.animations.is_empty());
        assert!(!mask.invert);
        let glow: Effect =
            serde_json::from_value(serde_json::json!({"type":"glow","sigma":1,"color":[1,1,1,1]}))
                .unwrap();
        assert_eq!(
            glow,
            Effect::Glow {
                sigma: 1.0,
                color: [1.0; 4],
                intensity: 1.0
            }
        );
        let radial = Gradient::Radial {
            center: [1.0, 1.0],
            radius: 2.0,
            stops: stops(),
        };
        let mut scene = scene;
        scene.layers[0].gradient = Some(radial);
        assert!(scene.validate().is_ok());
        let mut radial = serde_json::to_value(&scene).unwrap();
        radial["layers"][0]["gradient"]["extra"] = true.into();
        assert!(serde_json::from_value::<Scene>(radial).is_err());
    }

    #[test]
    fn v2_asset_identity_paths_and_mask_kind_references_validate() {
        let mut scene = v2_fixture();
        scene.assets[0].kind = AssetKind::Png;
        assert!(
            scene
                .validate()
                .unwrap_err()
                .iter()
                .any(|error| error.path == "layers[0].content.asset")
        );
        scene = v2_fixture();
        scene.assets[1].path = "../outside.png".into();
        scene.assets.push(scene.assets[0].clone());
        scene.layers[0].mask.as_mut().unwrap().content = Content::Image {
            asset: "missing".into(),
            width: 2.0,
            height: 2.0,
        };
        let errors = scene.validate().unwrap_err();
        assert!(errors.iter().any(|error| error.path == "assets[1].path"));
        assert!(
            errors
                .iter()
                .any(|error| error.message == "duplicate asset ID")
        );
        assert!(
            errors
                .iter()
                .any(|error| error.path == "layers[0].mask.content.asset")
        );
        scene = v2_fixture();
        scene.schema_version = 1;
        assert!(scene.validate().is_err());
        let limits = ResourceLimits {
            max_assets: 1,
            ..Default::default()
        };
        assert!(v2_fixture().validate_with_limits(&limits).is_err());
    }

    #[test]
    fn gradients_reject_bad_geometry_offsets_colors_and_stop_counts() {
        for bad_stops in [
            vec![stops()[0].clone()],
            vec![stops()[0].clone(); 17],
            vec![
                GradientStop {
                    offset: 0.5,
                    color: [1.0; 4],
                },
                GradientStop {
                    offset: 0.5,
                    color: [1.0; 4],
                },
            ],
            vec![
                GradientStop {
                    offset: 0.8,
                    color: [1.0; 4],
                },
                GradientStop {
                    offset: 0.2,
                    color: [1.0; 4],
                },
            ],
            vec![
                GradientStop {
                    offset: f64::NAN,
                    color: [1.0; 4],
                },
                stops()[1].clone(),
            ],
            vec![
                stops()[0].clone(),
                GradientStop {
                    offset: 1.0,
                    color: [2.0; 4],
                },
            ],
        ] {
            let mut scene = v2_fixture();
            scene.layers[0].gradient = Some(Gradient::Linear {
                start: [0.0; 2],
                end: [1.0, 0.0],
                stops: bad_stops,
            });
            assert!(scene.validate().is_err());
        }
        for gradient in [
            Gradient::Linear {
                start: [0.0; 2],
                end: [0.0; 2],
                stops: stops(),
            },
            Gradient::Linear {
                start: [f64::NAN, 0.0],
                end: [1.0, 0.0],
                stops: stops(),
            },
            Gradient::Radial {
                center: [0.0; 2],
                radius: 0.0,
                stops: stops(),
            },
            Gradient::Radial {
                center: [0.0; 2],
                radius: f64::INFINITY,
                stops: stops(),
            },
        ] {
            let mut scene = v2_fixture();
            scene.layers[0].gradient = Some(gradient);
            assert!(scene.validate().is_err());
        }
    }

    #[test]
    fn masks_share_motion_validation_evaluation_and_resource_counts() {
        let mut scene = v2_fixture();
        let mask = scene.layers[0].mask.as_mut().unwrap();
        assert_eq!(mask.evaluated_transform(5).x, 5.0);
        let layer_motion = Layer {
            id: "same".into(),
            content: mask.content.clone(),
            color: [1.0; 4],
            transform: mask.transform,
            animations: mask.animations.clone(),
            start_frame: 0,
            end_frame: None,
            gradient: None,
            mask: None,
            effects: vec![],
            timeline: None,
            motion_path: None,
            depth: None,
            text_motion: None,
            text_layout: None,
            karaoke: None,
            rig_attachment: None,
            rig_playback: None,
            backdrop: None,
            geometry: None,
            sampling: None,
            audio_driver: None,
            clip_clock: None,
        };
        assert_eq!(
            mask.evaluated_transform(5),
            layer_motion.evaluated_transform(5)
        );
        mask.animations.push(mask.animations[0].clone());
        mask.transform.opacity = 2.0;
        let errors = scene.validate().unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error.path == "layers[0].mask.transform.opacity")
        );
        assert!(
            errors
                .iter()
                .any(|error| error.path == "layers[0].mask.animations[1].property")
        );
        let limits = ResourceLimits {
            max_keyframes: 1,
            ..Default::default()
        };
        assert!(v2_fixture().validate_with_limits(&limits).is_err());
    }

    #[test]
    fn effect_parameters_and_peak_active_gaussian_work_are_bounded() {
        for sigma in [-1.0, 65.0, f64::NAN, f64::INFINITY] {
            let mut scene = v2_fixture();
            scene.layers[0].effects = vec![Effect::Blur { sigma }];
            assert!(scene.validate().is_err());
        }
        for intensity in [-1.0, 17.0, f64::NAN] {
            let mut scene = v2_fixture();
            scene.layers[0].effects = vec![Effect::Glow {
                sigma: 1.0,
                color: [1.0; 4],
                intensity,
            }];
            assert!(scene.validate().is_err());
        }
        assert_eq!(gaussian_filter_work(32, 32, 1.0), Some(14_336));
        assert_eq!(gaussian_filter_work(32, 32, 0.0), Some(0));
        assert_eq!(gaussian_filter_work(u32::MAX, u32::MAX, 64.0), None);
        let mut scene = v2_fixture();
        scene.layers[0].effects = vec![Effect::Blur { sigma: 1.0 }];
        let limits = ResourceLimits {
            max_filter_work: 14_336,
            ..Default::default()
        };
        assert!(scene.validate_with_limits(&limits).is_ok());
        let mut other = scene.layers[0].clone();
        other.id = "other".into();
        scene.layers.push(other);
        assert!(scene.validate_with_limits(&limits).is_err());
        scene.layers[0].end_frame = Some(300);
        scene.layers[1].start_frame = 300;
        assert!(scene.validate_with_limits(&limits).is_ok());
        scene.duration_frames = u64::MAX;
        assert!(scene.validate_with_limits(&limits).is_ok());
        let count_limits = ResourceLimits {
            max_effects_per_layer: 0,
            ..Default::default()
        };
        assert!(scene.validate_with_limits(&count_limits).is_err());
        let count_limits = ResourceLimits {
            max_total_effects: 1,
            ..Default::default()
        };
        assert!(scene.validate_with_limits(&count_limits).is_err());
    }

    #[test]
    fn explicit_migration_preserves_all_v1_values_and_is_idempotent() {
        let scene = fixture();
        let original = serde_json::to_value(&scene).unwrap();
        let migrated = migrate_to_v2(&scene).unwrap();
        assert_eq!(migrated.schema_version, 2);
        let mut restored = migrated.clone();
        restored.schema_version = 1;
        assert_eq!(restored, scene);
        assert_eq!(serde_json::to_value(restored).unwrap(), original);
        assert_eq!(migrate_to_v2(&migrated).unwrap(), migrated);
        assert_eq!(
            migrated.fps.frame_timestamp(u64::MAX).unwrap(),
            scene.fps.frame_timestamp(u64::MAX).unwrap()
        );
        let mut invalid = fixture();
        invalid.width = 0;
        assert!(migrate_to_v2(&invalid).is_err());
        let frozen = schema_json_for_version(1).unwrap();
        assert_eq!(frozen["properties"]["schema_version"]["const"], 1);
        assert!(frozen["properties"].get("assets").is_none());
        assert_eq!(
            frozen["$defs"]["Content"]["oneOf"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert!(schema_json_for_version(SCHEMA_VERSION + 1).is_err());
        let schema = schema_json();
        for name in ["Asset", "GradientStop", "Mask"] {
            assert_eq!(
                schema["$defs"][name]["additionalProperties"], false,
                "{name}"
            );
        }
        for name in ["Gradient", "Effect"] {
            for variant in schema["$defs"][name]["oneOf"].as_array().unwrap() {
                assert_eq!(variant["additionalProperties"], false, "{name}");
            }
        }
    }
}

#[cfg(test)]
mod scene34_anchor_tests {
    use super::*;
    use serde_json::json;

    fn source() -> serde_json::Value {
        json!({"schema_version":33,"name":"anchor","width":64,"height":64,
            "fps":{"numerator":30,"denominator":1},"duration_frames":10,
            "background":[0,0,0,0],"fonts":[],
            "layers":[{"id":"item","content":{"type":"rect","width":8,"height":6},
                "color":[1,1,1,1],"transform":{"x":4}}]})
    }

    fn parse(value: &serde_json::Value) -> Result<Scene, SceneParseError> {
        parse_scene_bytes(&serde_json::to_vec(value).unwrap())
    }

    #[test]
    fn frozen_wire_gates_anchor_presence_at_every_transform_site() {
        let base = source();
        let original = parse(&base).unwrap();
        let upgraded = migrate_to_v34(&original).unwrap();
        assert_eq!(upgraded.layers[0].transform.anchor, None);
        assert_eq!(upgraded.layers, original.layers);

        for anchor in [json!([0, 0]), json!(null)] {
            let mut layer = base.clone();
            layer["layers"][0]["transform"]["anchor"] = anchor.clone();
            assert!(parse(&layer).is_err());
            let mut mask = base.clone();
            mask["layers"][0]["mask"] = json!({"content":{"type":"circle","radius":1},
                "transform":{"anchor":anchor.clone()}});
            assert!(parse(&mask).is_err());
            let mut rig = base.clone();
            rig["rig"] = json!({"expressions":[{"id":"a","parts":[
                {"layer":"item","delta":{"anchor":anchor.clone()}}]}]});
            assert!(parse(&rig).is_err());
            let mut nested = base.clone();
            nested["compositions"] = json!([{"id":"child","width":64,"height":64,
                "duration_frames":10,"background":[0,0,0,0],"layers":[],
                "rig":{"expressions":[{"id":"a","parts":[
                    {"layer":"item","delta":{"anchor":anchor}}]}]}}]);
            assert!(parse(&nested).is_err());
        }
        let mut modern = base.clone();
        modern["schema_version"] = json!(34);
        modern["layers"][0]["transform"]["anchor"] = json!([4, 3]);
        let scene = parse(&modern).unwrap();
        scene.validate().unwrap();
        assert_eq!(scene.layers[0].transform.anchor, Some([4., 3.]));
        modern["layers"][0]["transform"]["anchor"] = json!(null);
        assert!(parse(&modern).is_err());
    }

    #[test]
    fn schema34_exposes_non_nullable_anchor_and_frozen_schema33_does_not() {
        let old = schema_json_for_version(33).unwrap();
        let new = schema_json_for_version(34).unwrap();
        assert_eq!(old["properties"]["schema_version"]["const"], 33);
        assert_eq!(new["properties"]["schema_version"]["const"], 34);
        assert!(
            old["$defs"]["Transform"]["properties"]
                .get("anchor")
                .is_none()
        );
        assert_eq!(
            new["$defs"]["Transform"]["properties"]["anchor"]["type"],
            "array"
        );
        assert!(
            new["$defs"]["Transform"]["properties"]["anchor"]
                .get("default")
                .is_none()
        );
        assert!(
            new["$defs"]["Transform"]["properties"]["anchor"]["description"]
                .as_str()
                .unwrap()
                .contains("local pixels")
        );
        assert_eq!(
            new["$defs"]["Transform"]["properties"]["anchor"]["minItems"],
            2
        );
        assert_eq!(
            new["$defs"]["Transform"]["properties"]["anchor"]["maxItems"],
            2
        );
    }
}

#[cfg(test)]
mod scene35_lens_tests {
    use super::*;
    use serde_json::{Value, json};

    fn scene(version: u32) -> Value {
        json!({"schema_version":version,"name":"lens","width":16,"height":16,
          "fps":{"numerator":30,"denominator":1},"duration_frames":2,
          "background":[0,0,0,1],"fonts":[],"layers":[{"id":"3d","color":[1,1,1,1],
          "content":{"type":"scene3d","scene":{"width":16,"height":16,
            "clear_rgba":[0,0,0,0],"samples":"center","meshes":[],"materials":[],"objects":[],
            "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
              "animations":{"translation":[],"rotation":[]},
              "projection":{"type":"perspective","vertical_fov_degrees":60},"near":1,"far":9},
            "ambient_rgb":[1,1,1],"lights":[]}}}]})
    }
    fn parse(value: &Value) -> Result<Scene, SceneParseError> {
        parse_scene_bytes(&serde_json::to_vec(value).unwrap())
    }
    #[test]
    fn light_position_tracks_are_versioned_even_when_empty_in_all_scopes() {
        for nested in [false, true] {
            for mask in [false, true] {
                let mut value = scene(35);
                value["layers"][0]["content"]["scene"]["lights"] = json!([{
                    "id":"sun","rotation_xyzw":[0,0,0,1],"rotation_keys":[],
                    "linear_rgb":[1,1,1],"intensity":1,"intensity_keys":[],
                    "shadow":{"type":"none"},"position_tracks":[]
                }]);
                if mask {
                    let content = value["layers"][0]["content"].clone();
                    value["layers"][0]["content"] = json!({"type":"rect","width":16,"height":16});
                    value["layers"][0]["mask"] = json!({"content":content});
                }
                if nested {
                    let layer = value["layers"][0].clone();
                    value["layers"] = json!([]);
                    value["compositions"] = json!([{"id":"child","width":16,"height":16,
                        "duration_frames":2,"background":[0,0,0,0],"layers":[layer]}]);
                }
                assert!(parse(&value).unwrap().validate().is_ok());
                value["schema_version"] = json!(34);
                assert!(parse(&value).is_err());
            }
        }
        let mut old = scene(34);
        old["layers"][0]["content"]["scene"]["lights"] = json!([{
            "id":"sun","rotation_xyzw":[0,0,0,1],"rotation_keys":[],
            "linear_rgb":[1,1,1],"intensity":1,"intensity_keys":[],"shadow":{"type":"none"}
        }]);
        assert!(parse(&old).unwrap().validate().is_ok());
        for version in 21..=34 {
            old["schema_version"] = json!(version);
            let mut flagged = old.clone();
            flagged["layers"][0]["content"]["scene"]["lights"][0]["position_tracks"] = json!([]);
            assert!(parse(&flagged).is_err(), "version {version}");
            assert!(schema_json_for_version(version).unwrap()["$defs"]["DirectionalLight3d"]["properties"]
                .get("position_tracks").is_none(), "version {version}");
        }
        let new = schema_json_for_version(35).unwrap();
        assert_eq!(
            new["$defs"]["DirectionalLight3d"]["properties"]["position_tracks"]["type"],
            "array"
        );
    }

    #[test]
    fn punctual_light_wire_requires_v35_in_layers_masks_and_compositions() {
        let mut value = scene(35);
        let native = &mut value["layers"][0]["content"]["scene"];
        native["lights"] = json!([{
            "id":"point","rotation_xyzw":[0,0,0,1],"rotation_keys":[],
            "linear_rgb":[1,1,1],"intensity":1,"intensity_keys":[],"shadow":{"type":"none"},
            "emitter":{"type":"point","position":[1,2,3],"range":5}
        }]);
        let accepted = parse(&value).unwrap();
        assert!(accepted.validate().is_ok());
        assert!(schema_json_for_version(35).unwrap()["$defs"]["PunctualEmitter3d"].is_object());
        let mut invalid = value.clone();
        invalid["layers"][0]["content"]["scene"]["lights"][0]["emitter"] = Value::Null;
        assert!(parse(&invalid).is_err());
        let mut legacy = value.clone();
        legacy["schema_version"] = json!(34);
        assert!(parse(&legacy).is_err());
        let mut typed = accepted.clone();
        typed.schema_version = 34;
        assert!(typed.validate().is_err());

        // Each root and nested mask must fail for the version gate alone.
        for as_mask in [false, true] {
            for nested in [false, true] {
                let mut scoped = value.clone();
                if as_mask {
                    let content = scoped["layers"][0]["content"].clone();
                    scoped["layers"][0]["content"] = json!({"type":"rect","width":16,"height":16});
                    scoped["layers"][0]["mask"] = json!({"content":content});
                }
                if nested {
                    let layer = scoped["layers"][0].clone();
                    scoped["layers"] = json!([]);
                    scoped["compositions"] = json!([{"id":"child","width":16,"height":16,
                        "duration_frames":2,"background":[0,0,0,0],"layers":[layer]}]);
                }
                assert!(parse(&scoped).unwrap().validate().is_ok());
                scoped["schema_version"] = json!(34);
                assert!(parse(&scoped).is_err());
            }
        }
    }

    #[test]
    fn metallic_roughness_wire_presence_is_versioned_in_all_scopes() {
        for nested in [false, true] {
            for mask in [false, true] {
                let mut value = scene(35);
                let mut content = value["layers"][0]["content"].clone();
                content["type"] = json!("scene3d_textured");
                content["textures"] =
                    json!({"mesh_uvs": [], "materials": [], "metallic_roughness": []});
                if mask {
                    value["layers"][0]["content"] = json!({"type":"rect","width":16,"height":16});
                    value["layers"][0]["mask"] = json!({"content":content});
                } else {
                    value["layers"][0]["content"] = content;
                }
                if nested {
                    let layer = value["layers"][0].clone();
                    value["layers"] = json!([]);
                    value["compositions"] = json!([{"id":"child","width":16,"height":16,
                        "duration_frames":2,"background":[0,0,0,0],"layers":[layer]}]);
                }
                assert!(parse(&value).unwrap().validate().is_ok());
                value["schema_version"] = json!(34);
                assert!(parse(&value).is_err());
            }
        }
        let schema = schema_json_for_version(35).unwrap();
        assert_eq!(
            schema["$defs"]["TextureBindings3d"]["properties"]["metallic_roughness"]["type"],
            "array"
        );
        let old = schema_json_for_version(34).unwrap();
        assert!(
            old["$defs"]["TextureBindings3d"]["properties"]
                .get("metallic_roughness")
                .is_none()
        );
    }

    #[test]
    fn emissive_texture_wire_presence_is_versioned_in_all_scopes() {
        for nested in [false, true] {
            for mask in [false, true] {
                let mut value = scene(35);
                let mut content = value["layers"][0]["content"].clone();
                content["type"] = json!("scene3d_textured");
                content["textures"] = json!({"mesh_uvs": [], "materials": [], "emissive": []});
                if mask {
                    value["layers"][0]["content"] = json!({"type":"rect","width":16,"height":16});
                    value["layers"][0]["mask"] = json!({"content":content});
                } else {
                    value["layers"][0]["content"] = content;
                }
                if nested {
                    let layer = value["layers"][0].clone();
                    value["layers"] = json!([]);
                    value["compositions"] = json!([{"id":"child","width":16,"height":16,
                        "duration_frames":2,"background":[0,0,0,0],"layers":[layer]}]);
                }
                assert!(parse(&value).unwrap().validate().is_ok());
                value["schema_version"] = json!(34);
                assert!(parse(&value).is_err());
            }
        }
        let schema = schema_json_for_version(35).unwrap();
        assert_eq!(
            schema["$defs"]["TextureBindings3d"]["properties"]["emissive"]["type"],
            "array"
        );
        let old = schema_json_for_version(34).unwrap();
        assert!(
            old["$defs"]["TextureBindings3d"]["properties"]
                .get("emissive")
                .is_none()
        );
    }

    #[test]
    fn normal_map_and_tangent_presence_are_versioned_in_all_scopes() {
        for field in ["normal_maps", "tangents"] {
            for nested in [false, true] {
                for mask in [false, true] {
                    let mut value = scene(35);
                    let mut content = value["layers"][0]["content"].clone();
                    content["type"] = json!("scene3d_textured");
                    content["textures"] = if field == "normal_maps" {
                        json!({"mesh_uvs": [], "materials": [], "normal_maps": []})
                    } else {
                        json!({"mesh_uvs": [{"mesh":"mesh", "uv": [[0,0]], "tangents": []}], "materials": []})
                    };
                    if mask {
                        value["layers"][0]["content"] =
                            json!({"type":"rect","width":16,"height":16});
                        value["layers"][0]["mask"] = json!({"content":content});
                    } else {
                        value["layers"][0]["content"] = content;
                    }
                    if nested {
                        let layer = value["layers"][0].clone();
                        value["layers"] = json!([]);
                        value["compositions"] = json!([{"id":"child","width":16,"height":16,
                            "duration_frames":2,"background":[0,0,0,0],"layers":[layer]}]);
                    }
                    assert!(parse(&value).is_ok(), "{field}");
                    value["schema_version"] = json!(34);
                    assert!(parse(&value).is_err(), "{field}");
                }
            }
        }
        let new = schema_json_for_version(35).unwrap();
        let old = schema_json_for_version(34).unwrap();
        for (owner, field) in [
            ("TextureBindings3d", "normal_maps"),
            ("MeshUvBinding3d", "tangents"),
        ] {
            assert_eq!(new["$defs"][owner]["properties"][field]["type"], "array");
            assert!(old["$defs"][owner]["properties"].get(field).is_none());
        }
        assert_eq!(
            new["$defs"]["PbrMaterial3d"]["properties"]["normal_scale"]["type"],
            "number"
        );
    }

    #[test]
    fn pbr_material_is_version_gated_and_rejects_null() {
        let mut value = scene(34);
        value["layers"][0]["content"]["scene"]["materials"] = json!([{
            "id":"surface", "base_rgba":[0.5,0.5,0.5,1], "alpha":{"type":"opaque"},
            "diffuse":1, "specular_rgb":[0,0,0], "shininess":16, "cull":"none",
            "pbr":{"metallic":0.5,"roughness":0.25}
        }]);
        assert!(parse(&value).is_err());
        value["schema_version"] = 35.into();
        assert!(parse(&value).unwrap().validate().is_ok());
        value["layers"][0]["content"]["scene"]["materials"][0]["pbr"] = Value::Null;
        assert!(parse(&value).is_err());
    }

    #[test]
    fn emissive_wire_is_linear_optional_and_not_nullable() {
        let mut value = scene(35);
        value["layers"][0]["content"]["scene"]["materials"] = json!([{
            "id":"glow","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
            "diffuse":1,"specular_rgb":[0,0,0],"shininess":1,"cull":"none",
            "pbr":{"metallic":0.5,"roughness":0.25,"emissive_rgb":[0.125,0.5,1.0]}
        }]);
        let parsed = parse(&value).unwrap();
        assert!(parsed.validate().is_ok());
        let schema = schema_json_for_version(35).unwrap();
        let field = &schema["$defs"]["PbrMaterial3d"]["properties"]["emissive_rgb"];
        assert_eq!(field["type"], "array");
        assert_eq!(field["minItems"], 3);
        assert_eq!(field["maxItems"], 3);
        assert!(
            field["description"]
                .as_str()
                .is_some_and(|text| text.contains("Linear"))
        );
        value["layers"][0]["content"]["scene"]["materials"][0]["pbr"]["emissive_rgb"] = Value::Null;
        assert!(parse(&value).is_err());
        value["schema_version"] = 34.into();
        assert!(parse(&value).is_err());
    }

    #[test]
    fn lens_is_absent_after_migration_and_new_wire_is_gated() {
        let original = parse(&scene(34)).unwrap();
        let upgraded = migrate_to_v35(&original).unwrap();
        assert_eq!(upgraded.schema_version, 35);
        assert_eq!(
            serde_json::to_value(&upgraded.layers).unwrap(),
            serde_json::to_value(&original.layers).unwrap()
        );
        let lens = json!({"aperture_radius":0.2,"focus_distance":4});
        let mut old = scene(34);
        old["layers"][0]["content"]["scene"]["camera"]["depth_of_field"] = lens.clone();
        assert!(parse(&old).is_err());
        old["schema_version"] = 35.into();
        assert!(parse(&old).unwrap().validate().is_ok());
        old["layers"][0]["content"]["scene"]["camera"]["depth_of_field"] = Value::Null;
        assert!(parse(&old).is_err());
    }
    #[test]
    fn lens_version_gate_covers_nested_compositions_and_masks() {
        for lens in [
            json!({"aperture_radius":0.2,"focus_distance":4}),
            Value::Null,
        ] {
            let mut source = scene(34);
            source["layers"][0]["content"]["scene"]["camera"]["depth_of_field"] = lens.clone();
            let layer = source["layers"][0].clone();
            source["layers"] = json!([]);
            source["compositions"] = json!([{"id":"dormant","width":16,"height":16,
                "duration_frames":2,"background":[0,0,0,0],"layers":[layer]}]);
            assert!(parse(&source).is_err());
            source["schema_version"] = 35.into();
            assert_eq!(parse(&source).is_ok(), !lens.is_null());

            let mut masked = scene(34);
            let mut content = masked["layers"][0]["content"].clone();
            content["scene"]["camera"]["depth_of_field"] = lens.clone();
            masked["layers"][0]["content"] = json!({"type":"rect","width":16,"height":16});
            masked["layers"][0]["mask"] = json!({"content":content});
            assert!(parse(&masked).is_err());
            masked["schema_version"] = 35.into();
            assert_eq!(parse(&masked).is_ok(), !lens.is_null());
        }
    }
    #[test]
    fn focus_object_is_nonnull_and_gated_in_nested_and_mask_content() {
        for nested in [false, true] {
            for as_mask in [false, true] {
                let mut value = scene(34);
                let mut content = value["layers"][0]["content"].clone();
                content["scene"]["camera"]["focus_object"] = json!("object");
                if as_mask {
                    value["layers"][0]["content"] = json!({"type":"rect","width":16,"height":16});
                    value["layers"][0]["mask"] = json!({"content":content});
                } else {
                    value["layers"][0]["content"] = content;
                }
                if nested {
                    let layer = value["layers"][0].clone();
                    value["layers"] = json!([]);
                    value["compositions"] = json!([{"id":"child","width":16,"height":16,"duration_frames":2,"background":[0,0,0,0],"layers":[layer]}]);
                }
                assert!(parse(&value).is_err());
                value["schema_version"] = json!(35);
                assert!(parse(&value).is_ok());
            }
        }
        let mut null = scene(35);
        null["layers"][0]["content"]["scene"]["camera"]["focus_object"] = Value::Null;
        assert!(parse(&null).is_err());
    }
    #[test]
    fn frozen_v34_schema_and_new_nonnull_wire_are_distinct() {
        let old = schema_json_for_version(34).unwrap();
        let new = schema_json_for_version(35).unwrap();
        assert!(
            old["$defs"]["Camera3d"]["properties"]
                .get("depth_of_field")
                .is_none()
        );
        assert_eq!(
            new["$defs"]["Camera3d"]["properties"]["depth_of_field"]["$ref"],
            "#/$defs/DepthOfField3d"
        );
    }
}
