use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_timeline_transition_kind_defaults_to_crossfade() {
        let implicit: TransitionSpec = serde_json::from_value(json!({"frames": 3})).unwrap();
        assert_eq!(implicit.kind, "crossfade");
        let explicit: TransitionSpec =
            serde_json::from_value(json!({"kind": "fade", "frames": 3})).unwrap();
        assert_eq!(explicit.kind, "fade");
        // A malformed explicit value must not silently become the default.
        assert!(
            serde_json::from_value::<TransitionSpec>(json!({"kind": null, "frames": 3})).is_err()
        );
        assert!(
            serde_json::from_value::<TransitionSpec>(json!({"kinde": "whip-pan", "frames": 3}))
                .is_err()
        );
        // Explicit kinds previously tolerated extra metadata; retain that behavior.
        assert!(
            serde_json::from_value::<TransitionSpec>(
                json!({"kind":"fade", "frames":3, "metadata":"kept-compatible"})
            )
            .is_ok()
        );
    }

    #[test]
    fn centered_rotation_uses_native_anchor_and_keeps_position_tracks() {
        let mut input = composition();
        input.scenes[0].elements = vec![
            serde_json::from_value(json!({
                "id":"bar", "kind":"rect", "x":10, "y":20,
                "width":40, "height":20, "pivot":"center",
                "enter":{"kind":"rotate_in", "duration_frames":10, "distance":90},
                "animate":[{"property":"x", "from":0, "to":20, "start_frame":0, "end_frame":10}]
            }))
            .unwrap(),
        ];
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(document["schema_version"], rve_scene::SCHEMA_VERSION);
        let layer = &document["layers"][0];
        assert_eq!(layer["transform"]["anchor"], json!([20.0, 10.0]));
        let tracks = layer["animations"].as_array().unwrap();
        let x = tracks
            .iter()
            .find(|track| track["property"] == "x")
            .unwrap();
        assert_eq!(x["keyframes"].as_array().unwrap().len(), 2);
        assert_eq!(x["keyframes"][0]["value"], 0.0);
        assert_eq!(x["keyframes"][1]["value"], 20.0);
        let rotation = tracks
            .iter()
            .find(|track| track["property"] == "rotation_degrees")
            .unwrap();
        assert_eq!(rotation["keyframes"][0]["value"], -90.0);
        assert_eq!(rotation["keyframes"][1]["value"], 0.0);
        assert!(compile(&input).is_err());
    }

    #[test]
    fn centered_text_uses_renderer_layout_and_rejects_missing_font() {
        let mut input = composition();
        input.font.path = "tools/motion/assets/NotoSans-Regular.ttf".into();
        input.font.family = "Noto Sans".into();
        input.scenes[0].elements = vec![
            serde_json::from_value(json!({
                "id":"label", "kind":"text", "text":"Long title\nSecond line", "x":0, "y":0,
                "size":24, "max_width":110, "pivot":"center", "reveal":{"kind":"typewriter"}
            }))
            .unwrap(),
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (document, _) = compile_cli_with_base(&input, &root).unwrap();
        let anchor = document["layers"][0]["transform"]["anchor"]
            .as_array()
            .unwrap();
        assert!(anchor[0].as_f64().unwrap() > 0.0);
        assert!(anchor[1].as_f64().unwrap() > 24.0);
        assert_eq!(document["schema_version"], rve_scene::SCHEMA_VERSION);
        input.font.path = "missing-font.ttf".into();
        assert!(
            compile_cli_with_base(&input, &root)
                .unwrap_err()
                .contains("pivot font")
        );
    }

    #[test]
    fn circle_and_component_pivots_use_their_local_geometry() {
        let mut input = composition();
        input.components = vec![serde_json::from_value(json!({
            "id":"nested", "width":80, "height":40, "duration_frames":30,
            "elements":[{"id":"dot", "kind":"circle", "radius":5, "x":0, "y":0, "pivot":"center"}]
        })).unwrap()];
        input.scenes[0].elements = vec![serde_json::from_value(json!({
            "id":"instance", "kind":"component", "component":"nested", "x":0, "y":0, "pivot":"center"
        })).unwrap()];
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(
            document["layers"][0]["transform"]["anchor"],
            json!([40.0, 20.0])
        );
        assert_eq!(
            document["compositions"][0]["layers"][0]["transform"]["anchor"],
            json!([0.0, 0.0])
        );
        assert_eq!(document["schema_version"], rve_scene::SCHEMA_VERSION);
    }

    #[test]
    fn fitted_fractional_viewport_keeps_the_authored_center() {
        let mut input = composition();
        input.assets = vec![
            serde_json::from_value(json!({
                "id":"picture", "kind":"png", "path":"examples/camera-study/assets/checker.png"
            }))
            .unwrap(),
        ];
        input.scenes[0].elements =
            vec![serde_json::from_value(json!({
            "id":"visual", "kind":"image", "asset":"picture", "fit":"contain",
            "x":10, "y":20, "width":10.5, "height":20.25, "pivot":"center",
            "animate":[{"property":"x", "from":10, "to":30, "start_frame":0, "end_frame":10}]
        })).unwrap()];
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (document, _) = compile_cli_with_base(&input, &root).unwrap();
        let layer = &document["layers"][0];
        assert_eq!(layer["transform"]["anchor"], json!([5.5, 10.5]));
        assert_eq!(layer["transform"]["x"], 9.75);
        assert_eq!(layer["transform"]["y"], 19.625);
        let x = layer["animations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|track| track["property"] == "x")
            .unwrap();
        assert_eq!(x["keyframes"][0]["value"], 9.75);
        assert_eq!(x["keyframes"][1]["value"], 29.75);
    }

    #[test]
    fn agent_compiler_does_not_resolve_cli_variable_bindings() {
        // The frozen agent path deserializes its composition directly.
        let input: Composition = serde_json::from_value(json!({
            "format_version": 1, "name": "agent", "width": 320, "height": 180,
            "fps": {"numerator": 30, "denominator": 1}, "background": "#000000",
            "theme": {"text": "#ffffff", "accent": "#ffffff", "muted": "#888888"},
            "font": {"path": "assets/font.ttf", "family": "Test"},
            "variables": [{"id": "title", "type": "string", "default": "changed"}],
            "bindings": [{"pointer": "/scenes/0/elements/0/text", "variable": "title"}],
            "scenes": [{"id": "one", "duration_frames": 30, "elements": [
                {"id": "text", "kind": "text", "text": "original", "x": 0, "y": 0, "size": 12}
            ]}]
        }))
        .unwrap();
        let (document, _) = compile_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(document["layers"][0]["content"]["text"], "original");
    }

    #[test]
    fn agent_compiler_rejects_cli_only_fit_even_on_non_image_elements() {
        let mut input = composition();
        // The new authoring field must not expand the frozen agent surface.
        input.scenes[0].elements[0].fit = Some(ImageFit::Contain);
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
    }

    #[test]
    fn gradient_text_uses_white_tint_warns_and_remains_cli_only() {
        let mut input = composition();
        // The source theme is intentionally non-white; gradient stops control paint.
        input.scenes[0].elements[0].gradient = Some(
            serde_json::from_value(json!({
                "type":"linear","start":[0,0],"end":[100,0],
                "stops":[{"offset":0,"color":"accent"},{"offset":1,"color":"#0000ff"}]
            }))
            .unwrap(),
        );
        input.scenes[0].elements[0].color = None;
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        let (scene, summary) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(scene["layers"][0]["color"], json!([1.0, 1.0, 1.0, 1.0]));
        assert!(
            summary
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "gradient_text_contrast_unchecked")
        );
    }

    #[test]
    fn fitted_radial_gradient_clips_fractional_padding_and_direct_fill_is_allowed() {
        let mut input = composition();
        input.assets.push(VisualAsset {
            id: "photo".into(),
            path: "examples/native3d-textured/pattern.png".into(),
            kind: VisualAssetKind::Png,
        });
        let element: Element = serde_json::from_value(json!({
            "id":"photo", "kind":"image", "asset":"photo", "x":0,"y":0,"width":40.5,"height":20,
            "fit":"cover", "gradient":{"type":"radial","center":[10,10],"radius":10,
              "stops":[{"offset":0,"color":"#ffffff"},{"offset":1,"color":"#000000"}]}
        }))
        .unwrap();
        input.scenes[0].elements.push(element);
        // Unequal fractional axes use a child clip while keeping radial paint circular.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (scene, _) = compile_cli_with_base(&input, &root).unwrap();
        assert!(scene["compositions"][0]["layers"][0]["mask"].is_object());
        assert_eq!(
            scene["layers"][2]["gradient"]["radius"].as_f64(),
            Some(10.0)
        );
        input.scenes[0].elements.last_mut().unwrap().fit = Some(ImageFit::Fill);
        let (scene, _) = compile_cli_with_base(&input, &root).unwrap();
        assert_eq!(scene["layers"][2]["gradient"]["type"], "radial");
    }

    #[test]
    fn element_windows_preserve_agent_freeze_and_avoid_unrelated_transition() {
        let mut input = composition();
        let element = &mut input.scenes[1].elements[0];
        // A mid-scene element must not inherit the scene boundary's auto entrance.
        element.start_frame = Some(20);
        element.end_frame = Some(40);
        element.enter = None;
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        let layer = document["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|layer| layer["id"] == "outro")
            .unwrap();
        assert_eq!(layer["start_frame"], 68);
        assert_eq!(layer["end_frame"], 88);
        assert!(layer["animations"].as_array().unwrap().is_empty());
        // A short element at the boundary retains the scene fade, even when
        // that transition's keyframes extend beyond the visibility window.
        input.scenes[1].elements[0].start_frame = Some(0);
        input.scenes[1].elements[0].end_frame = Some(5);
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap();
        let layer = scene
            .layers
            .iter()
            .find(|layer| layer.id == "outro")
            .unwrap();
        assert_eq!(layer.evaluated_transform(48).opacity, 0.0);
        // A window starting inside the entry samples the existing fade clock.
        input.scenes[1].elements[0].start_frame = Some(8);
        input.scenes[1].elements[0].end_frame = Some(20);
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap();
        let layer = scene
            .layers
            .iter()
            .find(|layer| layer.id == "outro")
            .unwrap();
        assert!((layer.evaluated_transform(56).opacity - 1.0 / 6.0).abs() < 1e-6);
        // A window ending inside the outgoing transition also samples its fade.
        input.scenes[0].elements[1].start_frame = Some(45);
        input.scenes[0].elements[1].end_frame = Some(52);
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap();
        let layer = scene.layers.iter().find(|layer| layer.id == "bar").unwrap();
        assert!((layer.evaluated_transform(50).opacity - 2.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn audio_timeline_is_cli_only_and_legacy_audio_stays_analysis_only() {
        let mut input = composition();
        // A legacy analysis WAV must not silently become an audible track.
        input.audio = Some(AudioSpec {
            path: "unused.wav".into(),
        });
        let (legacy, _) = compile(&input).unwrap();
        assert!(legacy.get("audio").is_none());
        input.audio_timeline = Some(
            serde_json::from_value(json!({
                "sample_rate":44100,"channels":1,"assets":[],"tracks":[]
            }))
            .unwrap(),
        );
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        input.audio = None;
        input.audio_timeline = Some(
            serde_json::from_value(json!({
                "sample_rate":48000,"channels":1,
                "assets":[{"id":"a","path":"voice.wav"}],
                "tracks":[{"id":"t","asset":"a","start_frame":0,"end_frame":1,
                    "channel_map":[[1]],"playback_rate":{"numerator":1,"denominator":2}}]
            }))
            .unwrap(),
        );
        let (audio_only, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        // A rate alone must select the new version even without any video clips.
        assert_eq!(audio_only["schema_version"], rve_scene::SCHEMA_VERSION);
        assert_eq!(
            audio_only["audio"]["tracks"][0]["playback_rate"]["denominator"],
            2
        );
        assert!(compile(&input).is_err());
    }

    #[test]
    fn linked_audio_tracks_use_compiled_clip_clock_and_reject_invalid_targets() {
        let mut frozen = composition();
        frozen.linked_audio_tracks = Some(vec![]);
        assert!(compile(&frozen).is_err());
        let mut input = composition();
        input.assets.push(
            serde_json::from_value(json!({"id":"footage","path":"clip.mp4","kind":"clip"}))
                .unwrap(),
        );
        input.scenes[1].elements.push(
            serde_json::from_value(json!({"id":"clip","kind":"video_clip",
            "x":0,"y":0,"width":64,"height":64,"asset":"footage","start_frame":3,"end_frame":20,
            "clip":{"source_fps":{"numerator":30,"denominator":1},"source_start_frame":5,
                "source_frames":90,"playback_rate":{"numerator":3,"denominator":2}}}))
            .unwrap(),
        );
        input.audio_timeline = Some(
            serde_json::from_value(json!({"sample_rate":48000,"channels":1,
            "assets":[{"id":"sound","path":"sound.wav"}],"tracks":[]}))
            .unwrap(),
        );
        input.linked_audio_tracks = Some(
            serde_json::from_value(json!([{"clip":"clip","id":"voice","asset":"sound",
            "source_start_sample":123,"source_end_sample":20000,"gain":0.5,"channel_map":[[1]]}]))
            .unwrap(),
        );
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        let track = &document["audio"]["tracks"][0];
        // Scene b begins at 60 - 12; layer visibility then starts three frames later.
        assert_eq!(
            (track["start_frame"].as_u64(), track["end_frame"].as_u64()),
            (Some(51), Some(68))
        );
        assert_eq!(track["source_start_sample"], 123);
        assert_eq!(
            track["playback_rate"],
            json!({"numerator":3,"denominator":2})
        );
        assert_eq!(document["schema_version"], rve_scene::SCHEMA_VERSION);
        assert!(compile(&input).is_err());
        input.scenes[1]
            .elements
            .last_mut()
            .unwrap()
            .clip
            .as_mut()
            .unwrap()
            .playback_rate = None;
        let (unit, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert!(unit["audio"]["tracks"][0].get("playback_rate").is_none());
        input.scenes[1]
            .elements
            .last_mut()
            .unwrap()
            .clip
            .as_mut()
            .unwrap()
            .playback_rate = Some(Fps {
            numerator: 3,
            denominator: 2,
        });
        let link = &mut input.linked_audio_tracks.as_mut().unwrap()[0];
        link.clip = "missing".into();
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("unknown root clip")
        );
        input.linked_audio_tracks.as_mut().unwrap()[0].clip = "title".into();
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("not a root video clip")
        );
        input.linked_audio_tracks.as_mut().unwrap()[0].clip = "clip".into();
        let duplicate = input.linked_audio_tracks.as_ref().unwrap()[0].clone();
        let mut second = duplicate.clone();
        second.id = "voice2".into();
        input.linked_audio_tracks.as_mut().unwrap().push(second);
        let (multiple, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(multiple["audio"]["tracks"].as_array().unwrap().len(), 2);
        assert_eq!(multiple["audio"]["tracks"][1]["start_frame"], 51);
        input.linked_audio_tracks.as_mut().unwrap()[1].id = duplicate.id.clone();
        assert!(compile_cli_with_base(&input, Path::new(".")).is_err());
        input.linked_audio_tracks = Some(vec![duplicate; 65]);
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("track budget")
        );
        input.audio_timeline = None;
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("requires an audio_timeline")
        );
        assert!(
            serde_json::from_value::<LinkedAudioTrack>(
                json!({"clip":"clip","id":"t","asset":"sound","channel_map":[[1]]})
            )
            .is_err()
        );
    }

    #[test]
    fn linked_audio_resolves_reused_nested_instances_and_clips_to_ancestor_windows() {
        let mut input = composition();
        input.assets.push(
            serde_json::from_value(json!({"id":"footage","path":"clip.mp4","kind":"clip"}))
                .unwrap(),
        );
        input.components = serde_json::from_value(json!([
            {"id":"inner","width":64,"height":64,"duration_frames":24,"elements":[
                {"id":"video","kind":"video_clip","asset":"footage","x":0,"y":0,"width":64,"height":64,
                 "start_frame":4,"end_frame":20,"clip":{"source_fps":{"numerator":30,"denominator":1},
                 "source_start_frame":0,"source_frames":100,"playback_rate":{"numerator":2,"denominator":1}}}]},
            {"id":"outer","width":64,"height":64,"duration_frames":24,"elements":[
                {"id":"child","kind":"component","component":"inner","x":0,"y":0,
                 "start_frame":3,"end_frame":18,"playback_start_frame":6}]}
        ])).unwrap();
        for (id, start, end, offset) in [("one", 10, 30, 7), ("two", 30, 50, 0)] {
            input.scenes[1].elements.push(
                serde_json::from_value(json!({"id":id,"kind":"component","component":"outer",
                "x":0,"y":0,"start_frame":start,"end_frame":end,"playback_start_frame":offset}))
                .unwrap(),
            );
        }
        input.audio_timeline = Some(
            serde_json::from_value(json!({"sample_rate":48000,"channels":1,
            "assets":[{"id":"sound","path":"sound.wav"}],"tracks":[]}))
            .unwrap(),
        );
        input.linked_audio_tracks = Some(serde_json::from_value(json!([
            {"instance_path":["one","child"],"clip":"video","id":"a","asset":"sound","source_start_sample":19200,"channel_map":[[1]]},
            {"instance_path":["two","child"],"clip":"video","id":"b","asset":"sound","source_start_sample":6400,"channel_map":[[1]]}
        ])).unwrap());
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        let tracks = document["audio"]["tracks"].as_array().unwrap();
        // The second scene starts at frame 48; both instances share a definition, not a clock.
        assert_eq!(
            (
                tracks[0]["start_frame"].as_u64(),
                tracks[0]["end_frame"].as_u64()
            ),
            (Some(58), Some(68))
        );
        assert_eq!(
            (
                tracks[1]["start_frame"].as_u64(),
                tracks[1]["end_frame"].as_u64()
            ),
            (Some(81), Some(95))
        );
        assert_eq!(
            tracks[0]["playback_rate"],
            json!({"numerator":2,"denominator":1})
        );
        assert_eq!(tracks[1]["source_start_sample"], 6400);
        input.linked_audio_tracks.as_mut().unwrap()[0].scene_crossfade = true;
        let (crossfaded, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        // The instance starts at frame 58, inside the scene's frame 48–60 overlap.
        assert_eq!(
            crossfaded["audio"]["tracks"][0]["transition"]["fade_in"],
            json!({"start":76800,"end":96000})
        );
        assert_eq!(crossfaded["schema_version"], rve_scene::SCHEMA_VERSION);
        input.linked_audio_tracks.as_mut().unwrap()[0].scene_crossfade = false;
        input.components[0].elements[0]
            .clip
            .as_mut()
            .unwrap()
            .playback_rate = None;
        let (unit, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert!(unit["audio"]["tracks"][0].get("playback_rate").is_none());
        input.components[0].elements[0]
            .clip
            .as_mut()
            .unwrap()
            .playback_rate = Some(Fps {
            numerator: 2,
            denominator: 1,
        });
        input.linked_audio_tracks.as_mut().unwrap()[0].instance_path[1] = "missing".into();
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("unknown instance")
        );
        input.linked_audio_tracks.as_mut().unwrap()[0].instance_path =
            vec!["one".into(), "child".into(), "video".into()];
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("not a component")
        );
        input.linked_audio_tracks.as_mut().unwrap()[0].instance_path = vec!["one".into(); 17];
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("depth budget")
        );
        input.linked_audio_tracks.as_mut().unwrap()[0].instance_path =
            vec!["one".into(), "child".into()];
        input.scenes[1]
            .elements
            .iter_mut()
            .find(|element| element.id == "one")
            .unwrap()
            .playback_start_frame = Some(100);
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("never active")
        );
    }

    #[test]
    fn linked_scene_crossfades_preserve_absolute_overlap_for_partial_clip_windows() {
        let mut input = composition();
        input.assets.push(
            serde_json::from_value(json!({"id":"clip-asset","path":"clip.mp4","kind":"clip"}))
                .unwrap(),
        );
        for (scene, id, start, end) in [(0, "out", 0, 60), (1, "in", 4, 20)] {
            input.scenes[scene].elements.push(serde_json::from_value(json!({"id":id,"kind":"video_clip","asset":"clip-asset",
                "x":0,"y":0,"width":64,"height":64,"start_frame":start,"end_frame":end,
                "clip":{"source_fps":{"numerator":30,"denominator":1},"source_start_frame":0,"source_frames":100}})).unwrap());
        }
        input.audio_timeline = Some(
            serde_json::from_value(json!({"sample_rate":48000,"channels":1,
            "assets":[{"id":"a","path":"a.wav"}],"tracks":[]}))
            .unwrap(),
        );
        input.linked_audio_tracks = Some(serde_json::from_value(json!([
            {"clip":"out","id":"out-audio","asset":"a","source_start_sample":0,"scene_crossfade":true,"channel_map":[[1]]},
            {"clip":"in","id":"in-audio","asset":"a","source_start_sample":0,"scene_crossfade":true,"fade_in_samples":17,"channel_map":[[1]]}
        ])).unwrap());
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        let tracks = document["audio"]["tracks"].as_array().unwrap();
        assert_eq!(document["schema_version"], rve_scene::SCHEMA_VERSION);
        assert_eq!(
            tracks[0]["transition"]["fade_out"],
            json!({"start":76800,"end":96000})
        );
        assert_eq!(tracks[1]["start_frame"], 52);
        assert_eq!(
            tracks[1]["transition"]["fade_in"],
            json!({"start":76800,"end":96000})
        );
        assert_eq!(tracks[1]["fade_in_samples"], 17);
        input.fps = Fps {
            numerator: 30000,
            denominator: 1001,
        };
        let (fractional, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(
            fractional["audio"]["tracks"][1]["transition"]["fade_in"],
            json!({"start":76876,"end":96096})
        );
        // Three scenes can overlap so both independent transition factors are active at once.
        input.scenes[1].transition_frames = 50;
        input.scenes.push(
            serde_json::from_value(json!({"id":"c","duration_frames":60,"transition_frames":50,
            "elements":[{"id":"last","kind":"rect","x":0,"y":0,"width":4,"height":4}]}))
            .unwrap(),
        );
        let (overlapping, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(
            overlapping["audio"]["tracks"][1]["transition"]["fade_in"],
            json!({"start":16016,"end":96096})
        );
        assert_eq!(
            overlapping["audio"]["tracks"][1]["transition"]["fade_out"],
            json!({"start":32032,"end":112112})
        );
        input.scenes.pop();
        input.scenes[1].transition_frames = 12;
        // Opt-in only: removing the flag preserves the original audio track behavior.
        for link in input.linked_audio_tracks.as_mut().unwrap() {
            link.scene_crossfade = false;
        }
        let (legacy, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert!(legacy["audio"]["tracks"][0].get("transition").is_none());
        assert!(legacy["audio"]["tracks"][1].get("transition").is_none());
        assert_eq!(legacy["schema_version"], rve_scene::SCHEMA_VERSION);
    }

    #[test]
    fn keyframe_tracks_respect_agent_freeze_and_property_collisions() {
        let mut input = composition();
        // Use an existing animated x property to test the shared collision path.
        let track: MotionTrack = serde_json::from_value(json!({"property":"x", "points":[
            {"frame":0,"value":0}, {"frame":10,"value":10}
        ]}))
        .unwrap();
        input.scenes[0].elements[1].keyframes.push(track.clone());
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("duplicate property")
        );
        input.scenes[0].elements[1].animate.clear();
        input.scenes[0].elements[1].keyframes.push(track);
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("duplicate property")
        );
        input.scenes[0].elements[1].keyframes.pop();
        input.scenes[0].elements[1].enter = Some(Enter {
            kind: "slide_left".into(),
            delay_frames: 0,
            duration_frames: 5,
            distance: None,
            easing: None,
        });
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("used by both")
        );
    }

    #[test]
    fn documented_template_and_style_lists_match_cli() {
        assert!(REFERENCE.contains(&format!(
            "| Repeated keyframe track | {MAX_REPEATED_KEYS} slots"
        )));
        let guide = include_str!("../../../docs/MOTION.md");
        for (label, names) in [
            ("Templates", TEMPLATES.to_vec()),
            ("Styles", STYLES.iter().map(|style| style.0).collect()),
        ] {
            let values = names
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ");
            assert!(
                guide
                    .lines()
                    .any(|line| line == format!("| {label} | {values} |"))
            );
        }
    }

    fn undocumented_motion_fields(page: &str) -> Vec<String> {
        use syn::{Meta, Token, punctuated::Punctuated};
        let mut missing = Vec::new();
        for source in [include_str!("lib.rs"), include_str!("layout.rs")] {
            for item in syn::parse_file(source).expect("Rust source parses").items {
                let syn::Item::Struct(item) = item else {
                    continue;
                };
                if !matches!(item.vis, syn::Visibility::Public(_)) {
                    continue;
                }
                let authored = item
                    .attrs
                    .iter()
                    .filter(|attr| attr.path().is_ident("derive"))
                    .flat_map(|attr| {
                        attr.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                            .unwrap()
                    })
                    .any(|path| {
                        path.segments
                            .last()
                            .is_some_and(|seg| seg.ident == "Deserialize")
                    });
                if !authored {
                    continue;
                }
                for field in item.fields {
                    let Some(name) = field.ident else { continue };
                    let attrs: Vec<_> = field
                        .attrs
                        .iter()
                        .filter(|attr| attr.path().is_ident("serde"))
                        .flat_map(|attr| {
                            attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
                                .unwrap()
                        })
                        .collect();
                    if attrs.iter().any(|meta| {
                        meta.path().is_ident("skip") || meta.path().is_ident("skip_deserializing")
                    }) {
                        continue;
                    }
                    // Use the spelling serialized in the authoring document when it differs from Rust.
                    let name = attrs
                        .iter()
                        .find_map(|meta| {
                            let Meta::NameValue(pair) = meta else {
                                return None;
                            };
                            if !pair.path.is_ident("rename") {
                                return None;
                            }
                            let syn::Expr::Lit(lit) = &pair.value else {
                                return None;
                            };
                            let syn::Lit::Str(value) = &lit.lit else {
                                return None;
                            };
                            Some(value.value())
                        })
                        .unwrap_or_else(|| name.to_string());
                    if !page.contains(&format!("`{name}`")) {
                        missing.push(format!("{}.{}", item.ident, name));
                    }
                }
            }
        }
        missing
    }

    #[test]
    fn reference_names_every_authored_field_and_serves_sections() {
        let missing = undocumented_motion_fields(REFERENCE);
        assert!(
            missing.is_empty(),
            "docs/MOTION_REFERENCE.md misses {}",
            missing.join(", ")
        );
        let altered = REFERENCE.replace("`linked_audio_tracks`", "links");
        assert!(
            undocumented_motion_fields(&altered)
                .contains(&"Composition.linked_audio_tracks".to_owned())
        );
        assert!(reference(Some("layout")).unwrap().starts_with("## Layout"));
        assert!(!reference(Some("limits")).unwrap().contains("## Verify"));
        assert_eq!(reference(None).unwrap(), REFERENCE);
        assert!(
            reference(Some("no-such-topic"))
                .unwrap_err()
                .contains("Layout")
        );
    }

    #[test]
    fn chains_start_each_entrance_when_the_previous_one_ends() {
        let mut input = composition();
        let scene = &mut input.scenes[0];
        let template = scene.elements[0].clone();
        scene.elements = [("a", 0, 4), ("b", 2, 6), ("c", 0, 3)]
            .into_iter()
            .map(|(id, delay_frames, duration_frames)| {
                let mut element = template.clone();
                element.id = id.into();
                element.enter = Some(Enter {
                    kind: "fade".into(),
                    delay_frames,
                    duration_frames,
                    distance: None,
                    easing: None,
                });
                element
            })
            .collect();
        scene.chains = vec![vec!["a".into(), "b".into(), "c".into()]];
        apply_chains(&mut input).unwrap();
        let delays: Vec<_> = input.scenes[0]
            .elements
            .iter()
            .map(|element| element.enter.as_ref().unwrap().delay_frames)
            .collect();
        assert_eq!(delays, [0, 6, 12]);
        input.scenes[0].chains = vec![vec!["nope".into()]];
        assert!(apply_chains(&mut input).is_err());
    }

    #[test]
    fn measured_subpixel_layout_survives_emission_and_preset_tracks() {
        let mut input = composition();
        input.scenes.truncate(1);
        input.scenes[0].elements = serde_json::from_value(json!([
            {"id":"first","kind":"rect","x":0,"y":0,"width":0.2,"height":1},
            {"id":"target","kind":"rect","x":0,"y":0,"width":2,"height":1,
                "start_frame":0,"end_frame":30,"repeat":1,
                "enter":{"kind":"slide_left","duration_frames":10}},
            {"id":"absolute","kind":"rect","x":0,"y":0,"width":2,"height":1,
                "animate":[{"property":"x","from":3,"to":5,"start_frame":0,"end_frame":10}]}
        ]))
        .unwrap();
        input.scenes[0].stacks = serde_json::from_value(json!([{
            "direction":"row","x":0.1,"y":0,"gap":0.3,
            "elements":["first","target","absolute"]
        }]))
        .unwrap();
        apply_stacks(&mut input, Path::new(".")).unwrap();
        let expected = f64::from(0.1_f32) + f64::from(0.2_f32) + f64::from(0.3_f32);
        let target = &input.scenes[0].elements[1];
        assert_eq!(target.position()[0], expected);
        assert_ne!(f64::from(target.x), expected);
        assert!(
            serde_json::to_value(target)
                .unwrap()
                .get("layout_position")
                .is_none()
        );
        apply_repeats(&mut input).unwrap();
        let (scene, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        for id in ["target", "target-loop-1"] {
            let layer = scene["layers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|layer| layer["id"] == id)
                .unwrap();
            assert_eq!(layer["transform"]["x"].as_f64().unwrap(), expected);
            let track = layer["animations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|track| track["property"] == "x")
                .unwrap();
            assert_eq!(
                track["keyframes"][0]["value"].as_f64().unwrap(),
                expected + 36.0
            );
            assert_eq!(track["keyframes"][1]["value"].as_f64().unwrap(), expected);
        }
        let absolute = scene["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|layer| layer["id"] == "absolute")
            .unwrap();
        let track = absolute["animations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|track| track["property"] == "x")
            .unwrap();
        assert_eq!(track["keyframes"][0]["value"], 3.0);
        assert_eq!(track["keyframes"][1]["value"], 5.0);
    }

    #[test]
    fn counter_binary_search_matches_per_frame_sampling_and_bounds_affixes() {
        let mut element = composition().scenes[0].elements[0].clone();
        element.start_frame = Some(0);
        element.end_frame = None;
        for (from, to, decimals) in [
            (0.0, 19.0, 0),
            (19.0, -17.0, 0),
            (-1.2, 1.3, 1),
            (0.0, 0.0, 6),
            (-0.9, -0.01, 2),
            (100.0, -100.0, 1),
            (1e308, -1e308, 2),
        ] {
            let count = Count {
                from,
                to,
                decimals,
                start_frame: 2,
                end_frame: 181,
                prefix: "#".into(),
                suffix: "%".into(),
            };
            let mut reference = Vec::new();
            let power = 10_f64.powi(i32::from(decimals));
            for offset in 0..=(count.end_frame - count.start_frame) {
                let value = from
                    + (to - from) * f64::from(offset)
                        / f64::from(count.end_frame - count.start_frame);
                let shown = (value * power).round() / power + 0.0;
                let text = format!("#{:.*}%", usize::from(decimals), shown);
                if reference
                    .last()
                    .is_none_or(|(_, previous)| previous != &text)
                {
                    reference.push((offset + count.start_frame, text));
                }
            }
            assert_eq!(counter_steps(&element, &count, 200).unwrap(), reference);
        }
        let long = Count {
            from: 0.0,
            to: 1.0,
            start_frame: 0,
            end_frame: u32::MAX - 1,
            decimals: 0,
            prefix: String::new(),
            suffix: String::new(),
        };
        let result = counter_steps(&element, &long, u32::MAX).unwrap();
        assert_eq!(result, vec![(0, "0".into()), (2_147_483_647, "1".into())]);
        let mut too_large = long;
        too_large.prefix = "a".repeat(1_048_576);
        assert!(
            counter_steps(&element, &too_large, u32::MAX)
                .unwrap_err()
                .contains("byte budget")
        );
    }

    #[test]
    fn counter_expansion_limits_copied_keyframe_memory() {
        let mut input = composition();
        input.scenes[0].duration_frames = 700;
        let element = &mut input.scenes[0].elements[0];
        element.count = Some(Count {
            from: 0.0,
            to: 599.0,
            start_frame: 0,
            end_frame: 599,
            decimals: 0,
            prefix: String::new(),
            suffix: String::new(),
        });
        element.keyframes = vec![MotionTrack {
            property: "x".into(),
            repeat: 0,
            yoyo: false,
            points: (0..4_000)
                .map(|frame| MotionPoint {
                    frame,
                    value: 0.0,
                    easing: None,
                })
                .collect(),
        }];
        let error = apply_counters(&mut input).unwrap_err();
        assert!(error.contains("temporary byte budget"), "{error}");
    }

    #[test]
    fn measured_stacks_union_counter_values_and_keep_repeat_positions() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut input = composition();
        input.font.path = "tools/motion/assets/NotoSans-Regular.ttf".into();
        input.font.family = "Noto Sans".into();
        input.scenes.truncate(1);
        input.scenes[0].elements = serde_json::from_value(json!([
            {"id":"counter", "kind":"text", "x":0, "y":0, "size":24, "max_width":300,
             "count":{"from":9,"to":100,"start_frame":0,"end_frame":20}},
            {"id":"tile", "kind":"rect", "x":0, "y":0, "width":20, "height":15,
             "start_frame":0,"end_frame":20,"repeat":1}
        ]))
        .unwrap();
        input.scenes[0].stacks = serde_json::from_value(json!([{
            "direction":"row", "x":15, "y":20, "gap":8, "elements":["counter","tile"]
        }]))
        .unwrap();
        apply_stacks(&mut input, &root).unwrap();
        let counter = input.scenes[0].elements[0].clone();
        let tile = input.scenes[0].elements[1].clone();
        let mut pivots = PivotCompiler::new(&input, &root);
        for (_, text) in counter_steps(&counter, counter.count.as_ref().unwrap(), 60).unwrap() {
            let mut variant = counter.clone();
            variant.text = Some(text);
            let content = element_content(&variant, &input.assets, &input.components).unwrap();
            let bounds = pivots.text_bounds(&variant, &content).unwrap();
            assert!(f64::from(counter.x) + bounds.right + 8.0 <= f64::from(tile.x) + 0.001);
        }
        apply_counters(&mut input).unwrap();
        apply_repeats(&mut input).unwrap();
        assert!(
            input.scenes[0]
                .elements
                .iter()
                .filter(|e| e.id.starts_with("counter"))
                .all(|e| (e.x, e.y) == (counter.x, counter.y))
        );
        let copies: Vec<_> = input.scenes[0]
            .elements
            .iter()
            .filter(|e| e.id.starts_with("tile"))
            .map(|e| (e.x, e.y))
            .collect();
        assert_eq!(copies, vec![(tile.x, tile.y), (tile.x, tile.y)]);
    }

    #[test]
    fn parameterized_component_stacks_measure_each_resolved_variant() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let document = json!({"format_version":1,"name":"variants","width":480,"height":180,
            "fps":{"numerator":30,"denominator":1},"background":"#000000",
            "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#888888"},
            "font":{"path":"tools/motion/assets/NotoSans-Regular.ttf","family":"Noto Sans"},
            "components":[{"id":"badge","width":200,"height":60,"duration_frames":30,
                "variables":[{"id":"label","type":"string","default":"short"}],
                "bindings":[{"pointer":"/elements/0/text","variable":"label"}],
                "elements":[{"id":"text","kind":"text","text":"short","size":20,"x":0,"y":0},
                    {"id":"box","kind":"rect","width":10,"height":10,"x":0,"y":0}],
                "stacks":[{"direction":"row","gap":3,"elements":["text","box"]}]}],
            "scenes":[{"id":"s","duration_frames":30,"elements":[
                {"id":"a","kind":"component","component":"badge","x":0,"y":0,"params":{"label":"A"}},
                {"id":"b","kind":"component","component":"badge","x":200,"y":0,"params":{"label":"A much longer title"}}]}]});
        let (compiled, _) =
            compile_cli_value_with_variables(document, &root, &root, &serde_json::Map::new())
                .unwrap();
        let compositions = compiled["compositions"].as_array().unwrap();
        let box_position = |text: &str| -> f64 {
            let owner = compositions
                .iter()
                .find(|item| item["layers"][0]["content"]["text"] == text)
                .unwrap();
            owner["layers"][1]["transform"]["x"].as_f64().unwrap()
        };
        assert!(box_position("A much longer title") > box_position("A"));
    }

    #[test]
    fn timeline_keeps_root_rig_on_global_subframe_clock_across_overlap() {
        let input = json!({
            "format_version":1, "name":"global rig", "width":160, "height":90,
            "fps":{"numerator":30,"denominator":1}, "background":"#00000000",
            "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#777777"},
            "font":{"path":"font.ttf","family":"Noto Sans"},
            "audio":{"path":"tone.wav"},
            "signals":{"version":1,"nodes":[{"id":"frame","expression":{"op":"frame"}}],
                "bindings":[{"layer":"first-dot","property":"y","signal":"frame","interpolation":"linear"}]},
            "camera":{"x":80,"y":45,"keyframes":[{"property":"zoom","points":[
                {"frame":0,"value":1},{"frame":37,"value":1.4}]}]},
            "rig":{
                "bones":[{"id":"body"}],
                "poses":[{"id":"left","bones":[]},
                    {"id":"right","bones":[{"bone":"body","delta":{"x":60,"rotation_degrees":70}}]}],
                "expressions":[{"id":"normal","parts":[]},
                    {"id":"small","parts":[{"layer":"second-dot","delta":{"scale_x":0.5}}]}],
                "playback":{"poses":[{"frame":0,"value":"left"},{"frame":37,"value":"right"}],
                    "expressions":[{"frame":0,"value":"normal"},{"frame":37,"value":"small"}]}
            },
            "scenes":[
                {"id":"timeline-postroll","duration_frames":20,"elements":[
                    {"id":"first-dot","kind":"circle","x":30,"y":30,"radius":5,"color":"accent","rig_attachment":{"bone":"body"}}]},
                {"id":"timeline-preroll","duration_frames":20,"transition_frames":2,"elements":[
                    {"id":"second-dot","kind":"circle","x":30,"y":30,"radius":5,"color":"accent","rig_attachment":{"bone":"body"},
                     "reactive":{"property":"scale_x","amount":0.5}}]}
            ]
        });
        let directory =
            std::env::temp_dir().join(format!("motion-timeline-rig-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("motion.json");
        write_test_wav(&directory.join("tone.wav"));
        std::fs::write(&path, serde_json::to_vec(&input).unwrap()).unwrap();
        let (direct, _) = compile_cli_value_with_variables(
            input.clone(),
            &directory,
            &directory,
            &serde_json::Map::new(),
        )
        .unwrap();
        let direct = rve_scene::parse_scene_bytes(&serde_json::to_vec(&direct).unwrap()).unwrap();
        let build = compile_timeline_with_variables(&path, None).unwrap();
        assert_eq!(build.scenes.len(), 2);
        assert_eq!(build.scenes[0].source_start_frame, 0);
        assert_eq!(build.scenes[1].source_start_frame, 18);
        for (scene_index, id, times) in [
            (0, "first-dot", vec![0, 5, 18]),
            (1, "second-dot", vec![18, 19, 36]),
        ] {
            let isolated = rve_scene::parse_scene_bytes(
                &serde_json::to_vec(&build.scenes[scene_index].document).unwrap(),
            )
            .unwrap();
            assert_eq!(isolated.background[3], 0.0);
            if scene_index == 1 {
                assert!(isolated.evaluate_tree(0).unwrap().layers.is_empty());
            }
            if scene_index == 0 {
                assert!(isolated.evaluate_tree(20).unwrap().layers.is_empty());
            }
            for whole in times {
                let sample = rve_scene::FrameSample::new(whole, 1, 2).unwrap();
                let original = direct.evaluate_tree_sample(sample).unwrap();
                let generated = isolated.evaluate_tree_sample(sample).unwrap();
                let original_layer = original
                    .layers
                    .iter()
                    .find(|layer| layer.layer.id == id)
                    .unwrap();
                let generated_layer = generated
                    .layers
                    .iter()
                    .find(|layer| layer.layer.id == id)
                    .unwrap();
                assert_eq!(
                    original_layer.rig.unwrap().source.matrix,
                    generated_layer.rig.unwrap().source.matrix
                );
                assert_eq!(original_layer.projection, generated_layer.projection);
            }
        }
        // A hard cut uses the same global clock without an overlap.
        let mut cut = input.clone();
        cut["scenes"][1]["transition_frames"] = json!(0);
        std::fs::write(&path, serde_json::to_vec(&cut).unwrap()).unwrap();
        let (direct_cut, _) =
            compile_cli_value_with_variables(cut, &directory, &directory, &serde_json::Map::new())
                .unwrap();
        let direct_cut =
            rve_scene::parse_scene_bytes(&serde_json::to_vec(&direct_cut).unwrap()).unwrap();
        let cut_build = compile_timeline_with_variables(&path, None).unwrap();
        assert_eq!(cut_build.scenes[1].source_start_frame, 20);
        let cut_scene = rve_scene::parse_scene_bytes(
            &serde_json::to_vec(&cut_build.scenes[1].document).unwrap(),
        )
        .unwrap();
        let cut_sample = rve_scene::FrameSample::new(20, 1, 2).unwrap();
        let original = direct_cut.evaluate_tree_sample(cut_sample).unwrap();
        let generated = cut_scene.evaluate_tree_sample(cut_sample).unwrap();
        assert_eq!(
            original.layers[0].rig.unwrap().source.matrix,
            generated.layers[0].rig.unwrap().source.matrix
        );

        let mut invalid = input.clone();
        invalid["rig"]["expressions"][1]["parts"][0]["layer"] = json!("missing");
        std::fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(
            compile_timeline_with_variables(&path, None)
                .err()
                .unwrap()
                .contains("unknown layer")
        );
        let mut invalid = input;
        invalid["rig"]["playback"]["poses"][1]["frame"] = json!(99);
        std::fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(compile_timeline_with_variables(&path, None).is_err());
    }

    #[test]
    fn file_compile_inspect_and_timeline_use_their_output_font_roots() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let project_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sandbox = project_root
            .join(".tmp")
            .join(format!("layout-roots-{}-{nonce}", std::process::id()));
        let input_root = sandbox.join("source");
        let output_root = sandbox.join("delivery");
        fs::create_dir_all(&input_root).unwrap();
        fs::create_dir_all(&output_root).unwrap();
        let font = project_root.join("tools/motion/assets/NotoSans-Regular.ttf");
        fs::copy(&font, output_root.join("font.ttf")).unwrap();
        let document = json!({"format_version":1,"name":"root check","width":320,"height":180,
            "fps":{"numerator":30,"denominator":1},"background":"#000000",
            "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#888888"},
            "font":{"path":"font.ttf","family":"Noto Sans"},"scenes":[{
            "id":"main","duration_frames":30,"elements":[
                {"id":"title","kind":"text","text":"Real measurement","x":0,"y":0,"size":24},
                {"id":"box","kind":"rect","width":20,"height":12,"x":0,"y":0}],
            "stacks":[{"direction":"row","x":10,"y":12,"gap":6,"elements":["title","box"]}]}]});
        let input = input_root.join("input.json");
        let output = output_root.join("scene.json");
        fs::write(&input, serde_json::to_vec(&document).unwrap()).unwrap();
        let inspection =
            inspect_file_with_variables_and_output(&input, None, Some(&output)).unwrap();
        let compiled = compile_file_with_variables(&input, &output, None).unwrap();
        assert_eq!(inspection["summary"], compiled["summary"]);
        assert!(inspect_file_with_variables(&input, None).is_err());
        assert!(compile_timeline_with_variables(&input, None).is_err());
        fs::copy(&font, input_root.join("font.ttf")).unwrap();
        let timeline = compile_timeline_with_variables(&input, None).unwrap();
        let direct: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
        assert_eq!(
            timeline.scenes[0].document["layers"][0]["transform"],
            direct["layers"][0]["transform"]
        );
        assert_eq!(
            timeline.scenes[0].document["layers"][1]["transform"],
            direct["layers"][1]["transform"]
        );
    }

    #[test]
    fn explicit_zero_conflicts_with_stack_placement_on_the_same_axis() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        // Keep the explicitly authored zero in the input JSON.
        let mut doc: Value = serde_json::from_slice(include_bytes!(
            "../../../examples/handoff-visual/motion/anchor-title.motion.json"
        ))
        .unwrap();
        doc["scenes"][0]["stacks"] = json!([{
            "direction":"row","x":0,"place":{"x":"end"},"elements":["title"]
        }]);
        let error = compile_cli_document(&serde_json::to_vec(&doc).unwrap(), &root).unwrap_err();
        assert!(error.contains("both x and place.x"), "{error}");
    }

    #[test]
    fn placed_stack_centres_measured_text_on_scene_and_component_canvases() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut input = composition();
        input.font.path = "tools/motion/assets/NotoSans-Regular.ttf".into();
        input.font.family = "Noto Sans".into();
        let texts = json!([{"id":"short","kind":"text","text":"Hi","size":40,"x":0,"y":0},
            {"id":"long","kind":"text","text":"A much longer line","size":24,"x":0,"y":0}]);
        let stack = json!([{"direction":"column","gap":12,"align":"center",
            "place":{"x":"center","y":"center"},"elements":["short","long"]}]);
        input.scenes.truncate(1);
        input.scenes[0].elements = serde_json::from_value(texts.clone()).unwrap();
        input.scenes[0].stacks = serde_json::from_value(stack.clone()).unwrap();
        input.components = serde_json::from_value(json!([{"id":"card","width":400,"height":300,
            "duration_frames":60,"elements":texts,"stacks":stack}]))
        .unwrap();
        apply_stacks(&mut input, &root).unwrap();
        let mut measure = PivotCompiler::new(&input, &root);
        for (elements, canvas) in [
            (&input.scenes[0].elements, [640.0, 360.0]),
            (&input.components[0].elements, [400.0, 300.0]),
        ] {
            // Union of the two measured text boxes, in owner coordinates.
            let mut union = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            let mut widths = Vec::new();
            for element in elements {
                let content = text_content(element, element.text.as_deref().unwrap()).unwrap();
                let bounds = measure.text_bounds(element, &content).unwrap();
                let [x, y] = element.position();
                union[0] = union[0].min(x + bounds.left);
                union[1] = union[1].min(y + bounds.top);
                union[2] = union[2].max(x + bounds.right);
                union[3] = union[3].max(y + bounds.bottom);
                widths.push(bounds.right - bounds.left);
            }
            assert!((widths[0] - widths[1]).abs() > 20.0);
            assert!(((union[0] + union[2]) / 2.0 - canvas[0] / 2.0).abs() < 1e-6);
            assert!(((union[1] + union[3]) / 2.0 - canvas[1] / 2.0).abs() < 1e-6);
        }
        input.scenes[0].stacks[0].x = 12.0;
        assert!(
            apply_stacks(&mut input, &root)
                .unwrap_err()
                .contains("both x")
        );
    }

    #[test]
    fn rig_example_compiles_through_the_cli_path_and_stays_out_of_the_agent_compiler() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/motion-rig");
        let bytes = include_bytes!("../../../examples/motion-rig/motion.json");
        let (document, _) = compile_cli_document(bytes, &root).unwrap();
        validate_cli_scene(&document).unwrap();
        assert_eq!(document["rig"]["bones"][0]["id"], "bob");
        let layers = document["layers"].as_array().unwrap();
        let layer = |id: &str| layers.iter().find(|layer| layer["id"] == id).unwrap();
        assert_eq!(layer("badge")["rig_attachment"]["bone"], "bob");
        assert_eq!(layer("echo")["rig_playback"]["poses"][1]["value"], "lift");
        let robot = document["compositions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|value| value["id"] == "motion-component-signal-robot")
            .unwrap();
        assert_eq!(robot["rig"]["bones"].as_array().unwrap().len(), 15);
        assert!(robot["layers"].as_array().unwrap().iter().any(|layer| {
            layer["id"] == "hand-right" && layer["rig_attachment"]["bone"] == "hand-right"
        }));
        // A playback override survives the wrapper that offsets the child clock.
        let mut offset: Value = serde_json::from_slice(bytes).unwrap();
        offset["scenes"][0]["elements"][1]["playback_start_frame"] = json!(30);
        let (document, _) =
            compile_cli_document(&serde_json::to_vec(&offset).unwrap(), &root).unwrap();
        validate_cli_scene(&document).unwrap();
        // Unknown bones are rejected by scene validation, not silently dropped.
        let mut broken: Value = serde_json::from_slice(bytes).unwrap();
        broken["scenes"][0]["elements"][2]["rig_attachment"]["bone"] = json!("nope");
        assert!(compile_cli_document(&serde_json::to_vec(&broken).unwrap(), &root).is_err());
        let frozen: Composition = serde_json::from_slice(bytes).unwrap();
        assert!(compile(&frozen).is_err());
        let mut root_only = composition();
        root_only.rig = Some(rve_scene::Rig::default());
        assert!(
            compile(&root_only)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        let mut attached = composition();
        attached.scenes[0].elements[0].rig_attachment =
            serde_json::from_value(json!({"bone":"root"})).unwrap();
        assert!(
            compile(&attached)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
    }

    #[test]
    fn component_and_nested_stacks_measure_text_and_circle_origins() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut input = composition();
        input.font.path = "tools/motion/assets/NotoSans-Regular.ttf".into();
        input.font.family = "Noto Sans".into();
        input.components = serde_json::from_value(json!([{
            "id":"badge","width":180,"height":80,"duration_frames":60,
            "elements":[{"id":"dot","kind":"circle","radius":8,"x":0,"y":0},
                {"id":"word","kind":"text","text":"A long title","size":20,"x":0,"y":0}],
            "stacks":[{"direction":"row","x":4,"y":6,"gap":3,"padding":2,
                "elements":["dot",{"direction":"column","elements":["word"]}]}]
        }]))
        .unwrap();
        apply_stacks(&mut input, &root).unwrap();
        let elements = &input.components[0].elements;
        assert_eq!((elements[0].x, elements[0].y), (14.0, 16.0));
        assert!(elements[1].x >= 25.0);
        let (document, _) = compile_cli_with_base(&input, &root).unwrap();
        let children = document["compositions"].as_array().unwrap();
        assert!(
            children
                .iter()
                .any(|value| value["id"] == "motion-component-badge")
        );
    }

    #[test]
    fn stacks_place_elements_along_the_main_axis() {
        let mut input = composition();
        let scene = &mut input.scenes[0];
        let template = scene.elements[0].clone();
        scene.elements = ["a", "b", "c"]
            .into_iter()
            .map(|id| {
                let mut element = template.clone();
                element.id = id.into();
                element.height = None;
                element
            })
            .collect();
        scene.elements[1].height = Some(30.0);
        scene.stacks = vec![Stack {
            direction: "column".into(),
            x: 40.0,
            y: 10.0,
            gap: 5.0,
            item_size: Some(20.0),
            elements: vec!["a".into(), "b".into(), "c".into()],
            align: None,
            justify: None,
            length: None,
            wrap: false,
            padding: Padding::default(),
            line_gap: None,
            place: None,
        }];
        apply_stacks(&mut input, Path::new(".")).unwrap();
        let placed: Vec<_> = input.scenes[0]
            .elements
            .iter()
            .map(|e| (e.x, e.y))
            .collect();
        assert_eq!(placed, [(40.0, 10.0), (40.0, 35.0), (40.0, 70.0)]);
        input.scenes[0].stacks = vec![Stack {
            direction: "row".into(),
            x: 0.0,
            y: 0.0,
            gap: 0.0,
            item_size: None,
            elements: vec!["missing".into()],
            align: None,
            justify: None,
            length: None,
            wrap: false,
            padding: Padding::default(),
            line_gap: None,
            place: None,
        }];
        assert!(apply_stacks(&mut input, Path::new(".")).is_err());
    }

    #[test]
    fn stagger_adds_increasing_delay_to_entrances_only() {
        let mut input = composition();
        let scene = &mut input.scenes[0];
        let template = scene.elements[0].clone();
        scene.elements = (0..3)
            .map(|index| {
                let mut element = template.clone();
                element.id = format!("e{index}");
                element.enter = (index != 1).then(|| Enter {
                    kind: "fade".into(),
                    delay_frames: 2,
                    duration_frames: 4,
                    distance: None,
                    easing: None,
                });
                element
            })
            .collect();
        scene.stagger_frames = 5;
        apply_stagger(&mut input).unwrap();
        let delays: Vec<_> = input.scenes[0]
            .elements
            .iter()
            .map(|element| element.enter.as_ref().map(|enter| enter.delay_frames))
            .collect();
        assert_eq!(delays, [Some(2), None, Some(7)]);
        assert_eq!(input.scenes[0].stagger_frames, 0);
    }

    #[test]
    fn repeat_and_yoyo_unroll_into_increasing_keyframes() {
        let point = |frame, value: f64, easing: Option<&str>| MotionPoint {
            frame,
            value,
            easing: easing.map(str::to_owned),
        };
        let mut track = MotionTrack {
            property: "x".into(),
            points: vec![
                point(10, 0.0, Some("ease_in")),
                point(20, 5.0, None),
                point(25, 9.0, None),
            ],
            repeat: 2,
            yoyo: true,
        };
        let frames = |points: &[MotionPoint]| {
            points
                .iter()
                .map(|p| (p.frame, p.value))
                .collect::<Vec<_>>()
        };
        let yoyo = repeated_points(&track).unwrap();
        assert_eq!(
            frames(&yoyo),
            [
                (10, 0.0),
                (20, 5.0),
                (25, 9.0),
                (30, 5.0),
                (40, 0.0),
                (50, 5.0),
                (55, 9.0)
            ]
        );
        // The 5 -> 0 return leg reuses the easing of the forward 0 -> 5 leg.
        assert_eq!(yoyo[3].easing.as_deref(), Some("ease_in"));
        assert_eq!(yoyo[4].easing.as_deref(), Some("ease_in"));
        track.yoyo = false;
        track.repeat = 1;
        let restart = repeated_points(&track).unwrap();
        assert_eq!(
            frames(&restart),
            [
                (10, 0.0),
                (20, 5.0),
                (25, 9.0),
                (26, 0.0),
                (36, 5.0),
                (41, 9.0)
            ]
        );
        assert_eq!(restart[2].easing.as_deref(), Some("step"));
        track.repeat = 5000;
        assert!(repeated_points(&track).is_err());
    }

    #[test]
    fn keyframe_source_budget_is_checked_before_compilation() {
        let mut input = composition();
        let limit = rve_scene::ResourceLimits::default().max_keyframes;
        // The whole source is admitted before a generated track is allocated.
        input.scenes[0].elements[0].keyframes.push(MotionTrack {
            property: "x".into(),
            points: vec![
                MotionPoint {
                    frame: 0,
                    value: 0.0,
                    easing: None
                };
                limit + 1
            ],
            repeat: 0,
            yoyo: false,
        });
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("resource limit")
        );
    }

    #[test]
    fn existing_visual_assets_compile_to_valid_scene() {
        let mut input = composition();
        input.assets = vec![
            VisualAsset {
                id: "photo".into(),
                path: "assets/photo.png".into(),
                kind: VisualAssetKind::Png,
            },
            VisualAsset {
                id: "logo".into(),
                path: "assets/logo.svg".into(),
                kind: VisualAssetKind::Svg,
            },
        ];
        for (id, kind, asset) in [("picture", "image", "photo"), ("mark", "svg", "logo")] {
            input.scenes[0].elements.push(
                serde_json::from_value(json!({
                    "id": id, "kind": kind, "asset": asset, "x": 4, "y": 6,
                    "width": 100, "height": 80
                }))
                .unwrap(),
            );
        }
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(document["assets"].as_array().unwrap().len(), 2);
        // Parse and validate through the real frozen scene contract.
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap();
        scene.validate().unwrap();
        assert!(
            document["layers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|layer| layer["content"]["asset"] == "photo")
        );
    }

    #[test]
    fn invalid_visual_asset_references_are_rejected() {
        let mut input = composition();
        input.assets.push(VisualAsset {
            id: "logo".into(),
            path: "assets/logo.svg".into(),
            kind: VisualAssetKind::Svg,
        });
        let image = json!({"id":"picture", "kind":"image", "asset":"logo", "x":0, "y":0, "width":10, "height":10});
        input.scenes[0]
            .elements
            .push(serde_json::from_value(image).unwrap());
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("wrong kind")
        );
        input.scenes[0].elements.last_mut().unwrap().asset = Some("missing".into());
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("unknown asset")
        );
        input.assets[0].path = "../outside.svg".into();
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("scene-relative")
        );
        input.assets[0].path = "assets/logo.svg".into();
        input.assets.push(input.assets[0].clone());
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("duplicate asset")
        );
    }

    fn composition() -> Composition {
        serde_json::from_value(json!({
            "format_version": 1,
            "name": "test",
            "width": 640,
            "height": 360,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#101010",
            "theme": {"text": "#ffffff", "accent": "#ffb76b", "muted": "#888888"},
            "font": {"path": "assets/font.ttf", "family": "Test"},
            "scenes": [
                {
                    "id": "a",
                    "duration_frames": 60,
                    "elements": [
                        {"id": "title", "kind": "text", "text": "HELLO", "size": 48.0, "x": 40.0, "y": 80.0, "color": "accent", "enter": {"kind": "slide_up", "duration_frames": 15}},
                        {"id": "bar", "kind": "rect", "width": 200.0, "height": 8.0, "radius": 4.0, "x": 40.0, "y": 160.0, "color": "accent", "animate": [{"property": "x", "from": 40.0, "to": 360.0, "start_frame": 10, "end_frame": 50, "easing": "ease_in_out"}]}
                    ]
                },
                {
                    "id": "b",
                    "duration_frames": 60,
                    "transition_frames": 12,
                    "elements": [
                        {"id": "outro", "kind": "text", "text": "RUST", "size": 64.0, "x": 40.0, "y": 120.0, "color": "#ffffff", "enter": {"kind": "fade", "delay_frames": 2, "duration_frames": 12}}
                    ]
                }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn native_vectors_validate_and_stay_out_of_frozen_agent_compiler() {
        let mut input = composition();
        let element: Element = serde_json::from_value(json!({
            "id":"curve", "kind":"vector", "x":10, "y":20,
            "shape":{"source":{"type":"inline","path":{"commands":[
                {"type":"move","to":[0,0]},
                {"type":"cubic","control1":[5,0],"control2":[5,10],"to":[10,10]}
            ]}}, "fill":false, "stroke":{"width":2}, "reveal":{"keyframes":[
                {"frame":0,"range":{"start":0,"end":0}},
                {"frame":20,"range":{"start":0,"end":1}}
            ]}}
        }))
        .unwrap();
        input.scenes[1].elements.push(element);
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(document["layers"][3]["content"]["type"], "vector");
        let shape = input.scenes[1].elements.last_mut().unwrap();
        shape.kind = "rect".into();
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("non-vector")
        );
        let shape = input.scenes[1].elements.last_mut().unwrap();
        shape.kind = "vector".into();
        shape.shape.as_mut().unwrap().fill = false;
        shape.shape.as_mut().unwrap().stroke = None;
        assert!(compile_cli_with_base(&input, Path::new(".")).is_err());
    }

    #[test]
    fn reusable_components_are_scoped_validated_and_cli_only() {
        let mut input = composition();
        input.components = serde_json::from_value(json!([
            {"id":"label","width":40,"height":20,"duration_frames":30,
             "elements":[{"id":"inner","kind":"rect","x":0,"y":0,"width":10,"height":10}]},
            {"id":"wrapper","width":40,"height":20,"duration_frames":30,
             "elements":[{"id":"inner","kind":"component","component":"label","x":0,"y":0}]}
        ]))
        .unwrap();
        input.scenes[0].elements.push(
            serde_json::from_value(
                json!({"id":"instance","kind":"component","component":"wrapper","x":20,"y":20}),
            )
            .unwrap(),
        );
        assert!(compile(&input).is_err());
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(document["compositions"].as_array().unwrap().len(), 2);
        assert_eq!(
            document["layers"][2]["content"]["composition"],
            "motion-component-wrapper"
        );
        input.components[0].elements[0] = serde_json::from_value(
            json!({"id":"cycle","kind":"component","component":"wrapper","x":0,"y":0}),
        )
        .unwrap();
        assert!(compile_cli_with_base(&input, Path::new(".")).is_err());
        input.components[0].elements[0].component = Some("missing".into());
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("unknown component")
        );
    }

    #[test]
    fn external_component_files_are_cli_only() {
        let mut input = composition();
        input.component_files = Some(vec!["library.json".into()]);
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("resolved")
        );
    }

    #[test]
    fn nested_clip_component_uses_scene24() {
        let mut input = composition();
        input.assets.push(VisualAsset {
            id: "clip".into(),
            path: "clip.mp4".into(),
            kind: VisualAssetKind::Clip,
        });
        input.components = serde_json::from_value(json!([{"id":"clipper","width":64,"height":64,"duration_frames":30,
            "elements":[{"id":"footage","kind":"video_clip","asset":"clip","x":0,"y":0,"width":64,"height":64,
            "clip":{"source_fps":{"numerator":30,"denominator":1},"source_start_frame":0,"source_frames":30}}]}])).unwrap();
        input.scenes[0].elements.push(
            serde_json::from_value(
                json!({"id":"instance","kind":"component","component":"clipper","x":0,"y":0}),
            )
            .unwrap(),
        );
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(document["schema_version"], rve_scene::SCHEMA_VERSION);
        assert_eq!(
            document["compositions"][0]["layers"][0]["content"]["type"],
            "video_clip"
        );
    }

    #[test]
    fn component_playback_start_preserves_parent_clock_and_fractional_child_time() {
        let mut input = composition();
        input.components = serde_json::from_value(
            json!([{"id":"item","width":40,"height":20,"duration_frames":60,
            "elements":[{"id":"shape","kind":"rect","x":0,"y":0,"width":10,"height":10}]}]),
        )
        .unwrap();
        input.scenes[0].elements.push(serde_json::from_value(json!({"id":"offset","kind":"component","component":"item","x":0,"y":0,
            "start_frame":5,"end_frame":20,"playback_start_frame":7,
            "keyframes":[{"property":"x","points":[{"frame":5,"value":0},{"frame":15,"value":10}]}]})).unwrap());
        assert!(compile(&input).is_err());
        let (doc, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap();
        scene.validate().unwrap();
        let tree = scene.evaluate_tree(10).unwrap();
        let parent = tree.layers.iter().find(|l| l.layer.id == "offset").unwrap();
        assert_eq!(parent.layer.evaluated_transform(10).x, 5.0);
        assert_eq!(
            parent.child.as_ref().unwrap().layers[0]
                .child
                .as_ref()
                .unwrap()
                .frame,
            12
        );
        let sample = rve_scene::FrameSample::new(19, 1, 2).unwrap();
        let tree = scene.evaluate_tree_sample(sample).unwrap();
        let parent = tree.layers.iter().find(|l| l.layer.id == "offset").unwrap();
        assert_eq!(
            parent.child.as_ref().unwrap().layers[0]
                .child
                .as_ref()
                .unwrap()
                .frame,
            rve_scene::FrameSample::new(21, 1, 2).unwrap()
        );
        input.scenes[0]
            .elements
            .last_mut()
            .unwrap()
            .playback_start_frame = Some(u64::MAX);
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("overflow")
        );
        let element = input.scenes[0].elements.last_mut().unwrap();
        element.kind = "rect".into();
        element.component = None;
        element.width = Some(10.0);
        element.height = Some(10.0);
        element.playback_start_frame = Some(1);
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("requires a component")
        );
    }

    #[test]
    fn video_clips_compile_to_valid_scene24_without_widening_agent() {
        let mut input = composition();
        input.assets.push(VisualAsset {
            id: "movie".into(),
            path: "movie.mp4".into(),
            kind: VisualAssetKind::Clip,
        });
        let element: Element = serde_json::from_value(json!({"id":"video", "kind":"video_clip", "x":0,"y":0,
            "width":320,"height":180,"asset":"movie", "start_frame":5,"end_frame":40,
            "clip":{"source_fps":{"numerator":30000,"denominator":1001},"source_start_frame":10,"source_frames":100}})).unwrap();
        input.scenes[0].elements.push(element);
        assert!(compile(&input).is_err());
        let (document, _) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(document["schema_version"], rve_scene::SCHEMA_VERSION);
        assert_eq!(document["layers"][2]["content"]["type"], "video_clip");
        assert_eq!(
            document["layers"][2]["timeline"]["stages"][0]["mapping"]["start_frame"],
            5
        );
        assert_eq!(document["layers"][2]["content"]["source_start_frame"], 10);
        assert_eq!(
            document["layers"][2]["content"]["source_fps"]["denominator"],
            1001
        );
        input.scenes[0].elements[2].animate = vec![serde_json::from_value(json!({
            "property":"x","from":0,"to":10,"start_frame":0,"end_frame":20,"easing":"ease_in_out"
        })).unwrap()];
        let (fallback, summary) = compile_cli_with_base(&input, Path::new(".")).unwrap();
        assert_eq!(fallback["schema_version"], rve_scene::SCHEMA_VERSION);
        assert_eq!(fallback["layers"][2]["content"]["type"], "video_clip");
        assert_eq!(
            fallback["layers"][2]["clip_clock"],
            json!({"numerator":1,"denominator":1})
        );
        assert_eq!(
            fallback["layers"][2]["animations"][0]["keyframes"][0]["frame"],
            0
        );
        assert!(
            !summary
                .diagnostics
                .iter()
                .any(|d| d.code == "clip_clock_resampling")
        );
        input.scenes[0].elements[2].animate.clear();
        input.scenes[0].elements[2]
            .clip
            .as_mut()
            .unwrap()
            .source_frames = 0;
        assert!(compile_cli_with_base(&input, Path::new(".")).is_err());
        input.scenes[0].elements[2]
            .clip
            .as_mut()
            .unwrap()
            .source_frames = 100;
        input.assets[0].kind = VisualAssetKind::Png;
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("wrong kind")
        );
        input.assets[0].kind = VisualAssetKind::Clip;
        input.scenes[0].elements[2]
            .clip
            .as_mut()
            .unwrap()
            .source_fps
            .denominator = 0;
        assert!(compile_cli_with_base(&input, Path::new(".")).is_err());
        input.scenes[0].elements[2]
            .clip
            .as_mut()
            .unwrap()
            .source_fps
            .denominator = 1001;
        input.scenes[0].elements[2].kind = "rect".into();
        assert!(
            compile_cli_with_base(&input, Path::new("."))
                .unwrap_err()
                .contains("non-video")
        );
    }

    #[test]
    fn compiles_crossfade_and_animation_tracks() {
        let (document, summary) = compile(&composition()).unwrap();
        assert_eq!(summary.duration_frames, 108);
        assert_eq!(summary.scene_count, 2);
        assert_eq!(summary.layer_count, 3);
        assert_eq!(document["schema_version"], SCENE_VERSION);
        // The frozen agent entry point retains its established scene contract.
        let (frozen, _) = compile_frozen_agent_with_base(&composition(), Path::new(".")).unwrap();
        assert_eq!(frozen["schema_version"], FROZEN_AGENT_SCENE_VERSION);
        assert_eq!(document["duration_frames"], 108);
        assert_eq!(document["layers"][0]["start_frame"], 0);
        assert!(
            document["layers"][1]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "x")
        );
        assert_eq!(document["layers"][1]["end_frame"], 60);
        // Outgoing title fades over the final 12 frames of scene a.
        let animations = document["layers"][0]["animations"].as_array().unwrap();
        let opacity = animations
            .iter()
            .find(|track| track["property"] == "opacity")
            .unwrap();
        let frames: Vec<i64> = opacity["keyframes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|keyframe| keyframe["frame"].as_i64().unwrap())
            .collect();
        assert_eq!(frames, vec![0, 15, 48, 54]);
    }

    #[test]
    fn repeated_element_ids_are_rejected() {
        let mut value = composition();
        value.scenes[1].elements[0].id = "title".into();
        let error = compile(&value).unwrap_err();
        assert!(error.contains("duplicate element id"), "{error}");
    }

    #[test]
    fn animation_cannot_collide_with_entrance() {
        let mut value = composition();
        value.scenes[0].elements[0].animate.push(
            serde_json::from_value(json!({
                "property": "opacity", "from": 1.0, "to": 0.0,
                "start_frame": 20, "end_frame": 30
            }))
            .unwrap(),
        );
        let error = compile(&value).unwrap_err();
        assert!(error.contains("used by both animate"), "{error}");
    }

    #[test]
    fn transitions_cannot_exceed_scene_duration() {
        let mut value = composition();
        value.scenes[1].transition_frames = 60;
        let error = compile(&value).unwrap_err();
        assert!(
            error.contains("transition frames must be smaller"),
            "{error}"
        );
    }

    #[test]
    fn unknown_color_token_is_rejected() {
        let mut value = composition();
        value.scenes[0].elements[0].color = Some(ColorSpec::Token("brand".into()));
        let error = compile(&value).unwrap_err();
        assert!(error.contains("unknown color token"), "{error}");
    }

    #[test]
    fn example_compiles_to_a_valid_scene24_document() {
        let composition: Composition = serde_json::from_str(include_str!(
            "../../../examples/motion-hyperframes-slice/motion.json"
        ))
        .unwrap();
        let (document, summary) = compile(&composition).unwrap();
        assert_eq!(summary.duration_frames, 183);
        let bytes = serde_json::to_vec(&document).unwrap();
        let scene = rve_scene::parse_scene_bytes(&bytes).unwrap();
        assert_eq!(scene.duration_frames, 183);
        assert_eq!(scene.layers.len(), 9);
    }

    #[test]
    fn captions_compile_to_windowed_text_layers() {
        let mut value = composition();
        value.scenes[0].captions.push(Caption {
            text: "A spoken line".into(),
            start_frame: 5,
            end_frame: 25,
            color: None,
            words: Vec::new(),
        });
        let (document, summary) = compile(&value).unwrap();
        assert_eq!(summary.layer_count, 4);
        let caption = &document["layers"][2];
        assert_eq!(caption["start_frame"], 5);
        assert_eq!(caption["end_frame"], 25);
        assert_eq!(caption["content"]["text"], "A spoken line");
    }

    #[test]
    fn audio_reactive_scale_tracks_follow_the_wav_envelope() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let wav = root.join(".tmp/motion-reactive-test.wav");
        fs::create_dir_all(wav.parent().unwrap()).unwrap();
        write_test_wav(&wav);
        let mut value = composition();
        value.audio = Some(AudioSpec {
            path: ".tmp/motion-reactive-test.wav".into(),
        });
        value.scenes[0].elements[0].reactive = Some(Reactive {
            property: "scale_x".into(),
            amount: 0.5,
        });
        let (document, summary) = compile_with_base(&value, &root).unwrap();
        let scale = document["layers"][0]["animations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|track| track["property"] == "scale_x")
            .unwrap();
        let values: Vec<f64> = scale["keyframes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|keyframe| keyframe["value"].as_f64().unwrap())
            .collect();
        assert_eq!(values.len(), 60);
        assert!(values.iter().any(|value| *value > 1.0));
        assert!(summary.diagnostics.is_empty());
        // Windowing must not shift the sampled absolute RMS envelope.
        value.scenes[0].elements[0].start_frame = Some(10);
        value.scenes[0].elements[0].end_frame = Some(50);
        let (windowed, _) = compile_cli_with_base(&value, &root).unwrap();
        let scale = windowed["layers"][0]["animations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|track| track["property"] == "scale_x")
            .unwrap();
        let windowed_values: Vec<f64> = scale["keyframes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|keyframe| keyframe["value"].as_f64().unwrap())
            .collect();
        assert_eq!(values, windowed_values);
    }

    #[test]
    fn lint_reports_off_canvas_elements() {
        let mut value = composition();
        value.scenes[0].elements[0].x = -10.0;
        let (_, summary) = compile(&value).unwrap();
        assert!(
            summary
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "off_canvas")
        );
    }

    #[test]
    fn init_template_writes_a_compilable_project() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(".tmp")
            .join(format!("motion-init-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let composition_path = init_template(&directory, "product").unwrap();
        assert!(directory.join("assets/NotoSans-Regular.ttf").is_file());
        let composition = load_composition(&composition_path).unwrap();
        let (_, summary) = compile_with_base(&composition, &directory).unwrap();
        assert_eq!(summary.scene_count, 2);
        assert!(summary.layer_count >= 4);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn word_level_caption_windows_compile_to_separate_layers() {
        let mut value = composition();
        value.scenes[0].captions.push(Caption {
            text: "ignored when words are present".into(),
            start_frame: 0,
            end_frame: 30,
            color: None,
            words: vec![
                WordCue {
                    text: "Hello".into(),
                    start_frame: 0,
                    end_frame: 10,
                },
                WordCue {
                    text: "Rust".into(),
                    start_frame: 10,
                    end_frame: 30,
                },
            ],
        });
        let (document, summary) = compile(&value).unwrap();
        assert_eq!(summary.layer_count, 5);
        assert_eq!(document["layers"][2]["content"]["text"], "Hello");
        assert_eq!(document["layers"][3]["content"]["text"], "Rust");
        assert_eq!(document["layers"][3]["start_frame"], 10);
        assert_eq!(document["layers"][3]["end_frame"], 30);
    }

    #[test]
    fn slide_and_zoom_transitions_emit_transform_tracks() {
        let mut value = composition();
        value.scenes[1].transition = Some(TransitionSpec {
            kind: "slide_left".into(),
            frames: None,
            ease: None,
            accent: None,
        });
        let (document, _) = compile(&value).unwrap();
        let outgoing = document["layers"][0]["animations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|track| track["property"] == "x");
        assert!(outgoing);
        value.scenes[1].transition = Some(TransitionSpec {
            kind: "zoom".into(),
            frames: None,
            ease: None,
            accent: None,
        });
        let (document, _) = compile(&value).unwrap();
        assert!(
            document["layers"][0]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "scale_x")
        );
    }

    fn cli(value: &Value) -> Result<(Value, Summary), String> {
        compile_cli_document(&serde_json::to_vec(value).unwrap(), Path::new("."))
    }

    fn codes(summary: &Summary) -> Vec<&str> {
        summary
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect()
    }

    #[test]
    fn every_template_compiles_with_every_style_on_the_cli_path() {
        for template in TEMPLATES {
            for (_, background, text, accent, muted) in STYLES {
                // The same substitution `init_template_with_style` writes to disk.
                let mut value = template_value(template);
                value["background"] = json!(background);
                value["theme"] = json!({"text": text, "accent": accent, "muted": muted});
                let (_, summary) =
                    cli(&value).unwrap_or_else(|error| panic!("{template}: {error}"));
                assert!(
                    summary.diagnostics.is_empty(),
                    "{template}: {:?}",
                    summary.diagnostics
                );
            }
        }
    }

    #[test]
    fn wipe_transitions_mask_both_scenes_instead_of_fading() {
        let mut value = template_value("product");
        value["scenes"][1]["transition"] = json!({"kind": "wipe_left", "frames": 12});
        let (document, _) = cli(&value).unwrap();
        let layers = document["layers"].as_array().unwrap();
        // Scene one is 0..75 and scene two starts at 63: complementary masks over 63..75.
        let key = |layer: &Value, index: usize| {
            let track = &layer["mask"]["animations"][0];
            assert_eq!(track["property"], "x");
            (
                track["keyframes"][index]["frame"].as_u64().unwrap(),
                track["keyframes"][index]["value"].as_f64().unwrap(),
            )
        };
        assert_eq!(
            (key(&layers[0], 0), key(&layers[0], 1)),
            ((63, 0.0), (75, 640.0))
        );
        assert_eq!(
            (key(&layers[3], 0), key(&layers[3], 1)),
            ((63, -640.0), (75, 0.0))
        );
        // The rule has no entrance or exit, so a fade transition would have added an opacity track.
        assert!(
            !layers[2]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "opacity")
        );
        value["scenes"][1]["transition"]["kind"] = json!("wipe_sideways");
        assert!(cli(&value).unwrap_err().contains("unsupported transition"));
        let mut legacy = composition();
        legacy.scenes[1].transition = Some(TransitionSpec {
            kind: "wipe_up".into(),
            frames: None,
            ease: None,
            accent: None,
        });
        assert!(
            compile(&legacy)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
    }

    #[test]
    fn exit_stagger_and_exit_chains_end_windows_early() {
        let mut input = composition();
        let scene = &mut input.scenes[0];
        let template = scene.elements[0].clone();
        scene.elements = [("a", 4), ("b", 6), ("c", 3)]
            .into_iter()
            .map(|(id, duration_frames)| {
                let mut element = template.clone();
                element.id = id.into();
                element.exit = Some(Exit {
                    kind: "fade".into(),
                    duration_frames,
                    distance: None,
                    easing: None,
                });
                element
            })
            .collect();
        let ends = |input: &Composition| -> Vec<_> {
            input.scenes[0]
                .elements
                .iter()
                .map(|element| element.end_frame)
                .collect()
        };
        let mut staggered = input.clone();
        staggered.scenes[0].exit_stagger_frames = 5;
        apply_exit_order(&mut staggered).unwrap();
        assert_eq!(ends(&staggered), [Some(50), Some(55), None]);
        let mut chained = input.clone();
        chained.scenes[0].exit_chains = vec![vec!["a".into(), "b".into(), "c".into()]];
        apply_exit_order(&mut chained).unwrap();
        // c fades over 57..60, b over 51..57, a over 47..51.
        assert_eq!(ends(&chained), [Some(51), Some(57), None]);
        compile_cli_with_base(&chained, Path::new(".")).unwrap();
        input.scenes[0].exit_chains = vec![vec!["nope".into()]];
        assert!(apply_exit_order(&mut input.clone()).is_err());
        assert!(
            compile(&input)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
    }

    #[test]
    fn element_repeat_replays_its_window_with_shifted_tracks() {
        let mut value = template_value("title");
        value["scenes"][0]["elements"][2] = json!({
            "id": "blip", "kind": "rect", "x": 50.0, "y": 222.0, "width": 20.0, "height": 20.0, "color": "accent",
            "start_frame": 10, "end_frame": 30, "repeat": 2,
            "enter": {"kind": "fade", "duration_frames": 5},
            "keyframes": [{"property": "x", "points": [{"frame": 10, "value": 50.0}, {"frame": 30, "value": 90.0}]}]
        });
        let (document, _) = cli(&value).unwrap();
        let layers = document["layers"].as_array().unwrap();
        let play = |index: usize| {
            let layer = &layers[index];
            let x = layer["animations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|track| track["property"] == "x")
                .unwrap();
            (
                layer["id"].as_str().unwrap(),
                layer["start_frame"].as_u64().unwrap(),
                layer["end_frame"].as_u64().unwrap(),
                x["keyframes"][0]["frame"].as_u64().unwrap(),
            )
        };
        assert_eq!(
            [play(2), play(3), play(4)],
            [
                ("blip", 10, 30, 10),
                ("blip-loop-1", 30, 50, 30),
                ("blip-loop-2", 50, 70, 50)
            ]
        );
        value["scenes"][0]["elements"][2]["repeat"] = json!(4);
        assert!(cli(&value).unwrap_err().contains("inside its scene"));
        value["scenes"][0]["elements"][2]
            .as_object_mut()
            .unwrap()
            .remove("end_frame");
        assert!(cli(&value).unwrap_err().contains("needs an `end_frame`"));
    }

    #[test]
    fn lint_reports_hidden_elements_full_window_entrances_and_stack_overflow() {
        let mut value = template_value("list");
        assert!(codes(&cli(&value).unwrap().1).is_empty());
        value["scenes"][0]["stacks"][0]["gap"] = json!(120.0);
        value["scenes"][0]["elements"][0]["opacity"] = json!(0.0);
        value["scenes"][0]["elements"][1]["enter"] = json!({"kind": "fade", "duration_frames": 20});
        value["scenes"][0]["elements"][1]["end_frame"] = json!(20);
        value["scenes"][0]["stagger_frames"] = json!(0);
        let (_, summary) = cli(&value).unwrap();
        let found = codes(&summary);
        for code in ["stack_overflow", "never_visible", "entrance_fills_window"] {
            assert_eq!(
                found.iter().filter(|found| **found == code).count(),
                1,
                "{code}: {found:?}"
            );
        }
    }

    #[test]
    fn iris_transition_masks_incoming_with_a_growing_circle_and_outgoing_with_its_inverse() {
        let mut value = template_value("product");
        value["scenes"][1]["transition"] = json!({"kind": "iris", "frames": 12});
        let (document, _) = cli(&value).unwrap();
        let layers = document["layers"].as_array().unwrap();
        // Scene one is 0..75 and scene two starts at 63, as in the wipe test.
        for (layer, invert) in [(&layers[0], true), (&layers[3], false)] {
            let mask = &layer["mask"];
            assert_eq!(
                (mask["content"]["type"].as_str(), mask["invert"].as_bool()),
                (Some("circle"), Some(invert))
            );
            assert_eq!(
                (
                    mask["transform"]["x"].as_f64(),
                    mask["transform"]["y"].as_f64()
                ),
                (Some(320.0), Some(180.0))
            );
            let keys = &mask["animations"][0]["keyframes"];
            assert_eq!(
                (keys[0]["frame"].as_u64(), keys[0]["value"].as_f64()),
                (Some(63), Some(0.0))
            );
            assert_eq!(
                (keys[1]["frame"].as_u64(), keys[1]["value"].as_f64()),
                (Some(75), Some(1.0))
            );
        }
        assert!(
            !layers[2]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "opacity")
        );
        assert!(
            wipe_mask((640, 360), ("iris", 63, 12), ("wipe_left", 120, 12))
                .unwrap_err()
                .contains("cannot share a scene")
        );
        let mut legacy = composition();
        legacy.scenes[1].transition = Some(TransitionSpec {
            kind: "iris".into(),
            frames: None,
            ease: None,
            accent: None,
        });
        assert!(
            compile(&legacy)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
    }

    #[test]
    fn camera_compiles_to_an_identity_based_root_camera_with_tracks_and_depth() {
        let mut value = template_value("title");
        value["camera"] = json!({"keyframes": [
            {"property": "zoom", "points": [{"frame": 0, "value": 1.0, "easing": "ease_out"}, {"frame": 30, "value": 1.2}]},
            {"property": "x", "points": [{"frame": 0, "value": 320.0}, {"frame": 30, "value": 360.0}]}
        ]});
        value["scenes"][0]["elements"][0]["depth"] = json!(500.0);
        let (document, _) = cli(&value).unwrap();
        let camera = &document["camera"];
        assert_eq!(camera["position"], json!([320.0, 180.0, -1000.0]));
        assert_eq!(camera["animations"][0]["property"], "zoom");
        assert_eq!(camera["animations"][1]["keyframes"][1]["value"], 360.0);
        assert_eq!(document["layers"][0]["depth"]["z"], 500.0);
        value["camera"]["keyframes"][0]["property"] = json!("z");
        assert!(cli(&value).unwrap_err().contains("camera track"));
        value.as_object_mut().unwrap().remove("camera");
        assert!(cli(&value).unwrap_err().contains("depth needs"));
        let mut legacy = composition();
        legacy.camera = Some(serde_json::from_value(json!({})).unwrap());
        assert!(
            compile(&legacy)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
    }

    #[test]
    fn count_expands_a_text_element_into_one_window_per_shown_value() {
        let mut value = template_value("title");
        value["scenes"][0]["elements"][2] = json!({
            "id": "n", "kind": "text", "text": "", "size": 40.0, "x": 50.0, "y": 222.0, "color": "accent",
            "enter": {"kind": "fade", "duration_frames": 5},
            "count": {"from": 0, "to": 3, "start_frame": 10, "end_frame": 40, "suffix": "%"}
        });
        let (document, _) = cli(&value).unwrap();
        let steps: Vec<_> = document["layers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|layer| layer["id"].as_str().unwrap().starts_with('n'))
            .map(|layer| {
                (
                    layer["id"].as_str().unwrap(),
                    layer["content"]["text"].as_str().unwrap(),
                    layer["start_frame"].as_u64().unwrap(),
                    layer["end_frame"].as_u64().unwrap(),
                )
            })
            .collect();
        // Rounding switches at the half-way frames 15, 25 and 35; the last value holds to the scene end.
        let end = document["layers"][0]["end_frame"].as_u64().unwrap();
        assert_eq!(
            steps,
            [
                ("n", "0%", 0, 15),
                ("n-count-1", "1%", 15, 25),
                ("n-count-2", "2%", 25, 35),
                ("n-count-3", "3%", 35, end)
            ]
        );
        let mut long = composition();
        long.scenes[0].duration_frames = 2000;
        long.scenes[0].elements[0].count = Some(
            serde_json::from_value(
                json!({"from": 0, "to": 1000, "start_frame": 0, "end_frame": 1000}),
            )
            .unwrap(),
        );
        assert!(
            apply_counters(&mut long.clone())
                .unwrap_err()
                .contains("600 values")
        );
        assert!(
            compile(&long)
                .unwrap_err()
                .contains("only by the motion CLI")
        );
        value["scenes"][0]["elements"][2]["count"] =
            json!({"from": 0, "to": 1, "start_frame": 9, "end_frame": 9});
        assert!(cli(&value).unwrap_err().contains("count needs"));
    }

    #[test]
    fn stacks_align_on_the_cross_axis_and_justify_space_between() {
        let mut input = composition();
        let scene = &mut input.scenes[0];
        let template = scene.elements[1].clone();
        scene.elements = [("a", 100.0, 10.0), ("b", 50.0, 30.0), ("c", 50.0, 20.0)]
            .into_iter()
            .map(|(id, width, height)| {
                let mut element = template.clone();
                (element.id, element.width, element.height, element.animate) =
                    (id.into(), Some(width), Some(height), Vec::new());
                element
            })
            .collect();
        scene.stacks = vec![Stack {
            direction: "row".into(),
            x: 20.0,
            y: 40.0,
            gap: 0.0,
            item_size: None,
            elements: vec!["a".into(), "b".into(), "c".into()],
            align: Some("center".into()),
            justify: Some("space_between".into()),
            length: Some(400.0),
            wrap: false,
            padding: Padding::default(),
            line_gap: None,
            place: None,
        }];
        apply_stacks(&mut input, Path::new(".")).unwrap();
        let placed: Vec<_> = input.scenes[0]
            .elements
            .iter()
            .map(|e| (e.x, e.y))
            .collect();
        // 200 px of free space gives two 100 px gaps; the row is 30 px tall.
        assert_eq!(placed, [(20.0, 50.0), (220.0, 40.0), (370.0, 45.0)]);
        assert_eq!(input.scenes[0].layout_bounds[0][2], 420.0);
        compile_cli_with_base(&input, Path::new(".")).unwrap();
        input.scenes[0].stacks[0].length = Some(100.0);
        assert!(
            apply_stacks(&mut input, Path::new("."))
                .unwrap_err()
                .contains("do not fit")
        );
        input.scenes[0].stacks[0].align = Some("middle".into());
        assert!(
            apply_stacks(&mut input, Path::new("."))
                .unwrap_err()
                .contains("align")
        );
    }

    #[test]
    fn theme_duration_and_easing_tokens_resolve_on_enter_and_exit() {
        let mut value = template_value("title");
        value["theme"]["durations"] = json!({"quick": 7});
        value["theme"]["easings"] = json!({"snappy": "back_out"});
        value["scenes"][0]["elements"][0]["enter"] =
            json!({"kind": "fade", "duration_frames": "quick", "easing": "snappy"});
        let mut resolved = value.clone();
        resolve_motion_tokens(&mut resolved).unwrap();
        assert_eq!(
            resolved["scenes"][0]["elements"][0]["enter"],
            json!({"kind": "fade", "duration_frames": 7, "easing": "back_out"})
        );
        cli(&value).unwrap();
        value["scenes"][0]["elements"][0]["enter"]["duration_frames"] = json!("slow");
        assert!(cli(&value).unwrap_err().contains("theme.durations"));
        value["scenes"][0]["elements"][0]["enter"]["duration_frames"] = json!(7);
        value["theme"]["easings"] = json!({"snappy": 3});
        assert!(cli(&value).unwrap_err().contains("theme easing"));
    }

    fn write_test_wav(path: &Path) {
        let rate = 8_000_u32;
        let frames = 8_000_u32;
        let mut data = Vec::with_capacity(frames as usize * 4);
        for frame in 0..frames {
            let amplitude = if (frame / 800) % 2 == 0 { 0.6 } else { 0.05 };
            let sample = (f64::sin(f64::from(frame) * 0.2) * amplitude * 32767.0) as i16;
            data.extend_from_slice(&sample.to_le_bytes());
            data.extend_from_slice(&sample.to_le_bytes());
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36_u32 + data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 4).to_le_bytes());
        bytes.extend_from_slice(&4_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&data);
        fs::write(path, bytes).unwrap();
    }
}

#[cfg(test)]
mod notation_integration_tests {
    use super::*;

    fn document() -> Value {
        json!({
            "format_version":1, "name":"notation", "width":640, "height":360,
            "fps":{"numerator":30,"denominator":1}, "background":"#101820",
            "theme":{"text":"#ffffff","accent":"#edcc62","muted":"#bbc3ce"},
            "font":{"path":"examples/handoff-visual/motion/assets/NotoSans-Regular.ttf",
                    "family":"Noto Sans"},
            "scenes":[{"id":"scene","duration_frames":60,"elements":[
                {"id":"source","kind":"code","text":"fn main() {}","language":"rust",
                 "x":10,"y":20,"size":16,"color":"accent",
                 "animate":[{"property":"x","from":10,"to":30,"start_frame":0,"end_frame":9}]},
                {"id":"equation","kind":"latex","text":"\\frac{a}{b}+\\alpha","x":80,"y":50,"size":24},
                {"id":"plain","kind":"rect","x":0,"y":0,"width":4,"height":4}
            ],"flow":{"type":"all","children":[
                {"type":"play","element":"source","duration_frames":20},
                {"type":"play","element":"equation","duration_frames":30}
            ]}}]
        })
    }

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn cli_lowers_notation_and_flow_without_losing_owner_tracks() {
        let input = document();
        let (scene, _) =
            compile_cli_document(&serde_json::to_vec(&input).unwrap(), &root()).unwrap();
        let layers = scene["layers"].as_array().unwrap();
        assert_eq!(
            layers
                .iter()
                .map(|layer| layer["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["source", "equation", "plain"]
        );
        assert_eq!(layers[0]["content"]["type"], "composition");
        assert_eq!(layers[0]["end_frame"], 20);
        assert_eq!(layers[1]["end_frame"], 30);
        assert!(
            layers[0]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "x")
        );
        let definitions = scene["compositions"].as_array().unwrap();
        let latex = definitions
            .iter()
            .find(|item| item["id"] == layers[1]["content"]["composition"])
            .unwrap();
        assert!(
            latex["layers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["content"]["type"] == "text")
        );
        assert!(
            latex["layers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["content"]["type"] == "rect")
        );
    }

    #[test]
    fn flow_refuses_duplicate_signal_targets_and_non_cli_compiler_refuses_flow() {
        let mut input = document();
        input["scenes"][0]["flow"] = json!({"type":"loop","count":2,"child":{
            "type":"play","element":"source","duration_frames":20}});
        input["signals"] = json!({"version":1,"nodes":[{"id":"v","expression":{"op":"constant","value":1}}],
            "bindings":[{"layer":"source","property":"x","signal":"v"}]});
        let error =
            compile_cli_document(&serde_json::to_vec(&input).unwrap(), &root()).unwrap_err();
        assert!(error.contains("flow duplicates signal target"), "{error}");
        input.as_object_mut().unwrap().remove("signals");
        let typed: Composition = serde_json::from_value(input).unwrap();
        assert!(compile(&typed).is_err());
    }

    #[test]
    fn notation_inside_component_keeps_scoped_signal_target() {
        let mut input = document();
        input["components"] = json!([{
            "id":"panel","width":400,"height":150,"duration_frames":60,
            "elements":[{"id":"label","kind":"code","text":"let x = 1;",
                "language":"rust","x":0,"y":0,"size":14}]
        }]);
        input["scenes"][0]["elements"] = json!([
            {"id":"panel-instance","kind":"component","component":"panel","x":5,"y":6}
        ]);
        input["scenes"][0].as_object_mut().unwrap().remove("flow");
        input["signals"] = json!({"version":1,
            "nodes":[{"id":"v","expression":{"op":"constant","value":12}}],
            "bindings":[{"composition":"motion-component-panel","layer":"label",
                "property":"x","signal":"v"}]
        });
        let (scene, _) =
            compile_cli_document(&serde_json::to_vec(&input).unwrap(), &root()).unwrap();
        let panel = scene["compositions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|component| component["id"] == "motion-component-panel")
            .unwrap();
        let label = &panel["layers"][0];
        assert_eq!(label["id"], "label");
        assert_eq!(label["content"]["type"], "composition");
        assert!(
            label["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "x")
        );
    }

    #[test]
    fn reveal_offsets_by_scene_and_layer_visibility_start() {
        let mut input = document();
        input["scenes"] = json!([
            {
                "id": "shot-1",
                "duration_frames": 90,
                "elements": [
                    {"id": "first", "kind": "text", "text": "ONE", "x": 10.0, "y": 10.0, "size": 24.0, "max_width": 200.0, "color": "text",
                     "reveal": {"kind": "typewriter", "start_frame": 5, "stagger_frames": 2}}
                ]
            },
            {
                "id": "shot-2",
                "duration_frames": 60,
                "elements": [
                    {"id": "second", "kind": "text", "text": "TWO", "x": 10.0, "y": 10.0, "size": 24.0, "max_width": 200.0, "color": "text",
                     "reveal": {"kind": "typewriter", "start_frame": 10, "stagger_frames": 2}},
                    {"id": "delayed", "kind": "text", "text": "THREE", "x": 10.0, "y": 40.0, "size": 24.0, "max_width": 200.0, "color": "text",
                     "start_frame": 15,
                     "reveal": {"kind": "fade", "start_frame": 4, "stagger_frames": 2, "duration_frames": 6}}
                ]
            }
        ]);
        let (scene, _) =
            compile_cli_document(&serde_json::to_vec(&input).unwrap(), &root()).unwrap();
        let layers = scene["layers"].as_array().unwrap();
        let by_id = |id: &str| layers.iter().find(|layer| layer["id"] == id).unwrap();
        assert_eq!(by_id("first")["text_motion"]["start_frame"], 5);
        assert_eq!(by_id("second")["text_motion"]["start_frame"], 100);
        assert_eq!(by_id("delayed")["text_motion"]["start_frame"], 109);
    }
}
