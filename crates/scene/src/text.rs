//! Shaped-cluster motion and exact root-audio cue bindings for scene seven.

use crate::{AudioTimeline, Content, Layer, Property, Track, Validator, valid_color};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextMotionUnit {
    ShapedCluster,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClusterOrder {
    #[default]
    Logical,
    VisualLeftToRight,
    VisualRightToLeft,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClusterAnchor {
    #[default]
    BaselineCenter,
    InkCenter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextMotion {
    /// Granularity of the animated text units.
    pub unit: TextMotionUnit,
    #[serde(default)]
    /// Order in which shaped clusters receive stagger.
    pub order: ClusterOrder,
    #[serde(default)]
    /// Local pivot selected for each animated cluster.
    pub anchor: ClusterAnchor,
    #[serde(default)]
    /// First mapped layer-local frame of the text motion.
    pub start_frame: u64,
    #[serde(default)]
    /// Delay in frames between successive clusters.
    pub stagger_frames: u64,
    #[serde(default)]
    #[schemars(length(max = 6))]
    /// Transform property tracks applied to each cluster.
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum KaraokeClock {
    // Empty struct variants reject extra clock fields instead of ignoring them.
    RootAudioWordCues {},
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KaraokeMode {
    Step,
    ClusterSweep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WordBinding {
    /// Index of the root audio word cue.
    pub cue_index: u32,
    /// First UTF-8 byte of the text range, inclusive.
    pub byte_start: u32,
    /// First UTF-8 byte after the text range, exclusive.
    pub byte_end: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Karaoke {
    /// Audio cue clock used for word timing.
    pub clock: KaraokeClock,
    #[schemars(length(min = 1, max = 100_000))]
    /// Text byte ranges bound to root audio word cues.
    pub bindings: Vec<WordBinding>,
    /// Word step or shaped-cluster sweep highlighting.
    pub mode: KaraokeMode,
    /// Straight-alpha encoded-sRGB colour before a cue.
    pub before_color: [f32; 4],
    /// Straight-alpha encoded-sRGB colour during a cue.
    pub active_color: [f32; 4],
    /// Straight-alpha encoded-sRGB colour after a cue.
    pub after_color: [f32; 4],
}

impl Validator<'_> {
    pub(super) fn text_features(
        &mut self,
        layer: &Layer,
        audio: Option<&AudioTimeline>,
        path: &str,
    ) {
        if layer.text_motion.is_none() && layer.karaoke.is_none() {
            return;
        }
        let Content::Text { text, .. } = &layer.content else {
            self.fail(path, "text_motion and karaoke require text layer content");
            return;
        };
        if let Some(motion) = &layer.text_motion {
            self.text_motion(motion, &format!("{path}.text_motion"));
        }
        if let Some(karaoke) = &layer.karaoke {
            self.karaoke(karaoke, text, audio, &format!("{path}.karaoke"));
        }
    }

    fn text_motion(&mut self, motion: &TextMotion, path: &str) {
        if motion.tracks.len() > 6 {
            self.fail(
                format!("{path}.tracks"),
                "at most six distinct motion properties are allowed",
            );
            return;
        }
        let count = motion.tracks.iter().fold(0usize, |count, track| {
            count.saturating_add(track.keyframes.len())
        });
        self.keyframes = self.keyframes.saturating_add(count);
        if self.keyframes > self.limits.max_keyframes {
            self.fail(
                format!("{path}.tracks"),
                "aggregate keyframe count exceeds resource budget",
            );
            return;
        }
        let mut properties = BTreeSet::new();
        for (index, track) in motion.tracks.iter().enumerate() {
            let track_path = format!("{path}.tracks[{index}]");
            if !properties.insert(track.property) {
                self.fail(
                    format!("{track_path}.property"),
                    "duplicate text motion property",
                );
            }
            if track.keyframes.is_empty() {
                self.fail(
                    format!("{track_path}.keyframes"),
                    "track requires at least one keyframe",
                );
            }
            let mut previous = None;
            for (key_index, key) in track.keyframes.iter().enumerate() {
                let key_path = format!("{track_path}.keyframes[{key_index}]");
                if previous.is_some_and(|frame| key.frame <= frame) {
                    self.fail(
                        format!("{key_path}.frame"),
                        "keyframe positions must be strictly increasing",
                    );
                }
                previous = Some(key.frame);
                if !self.coordinate(key.value) {
                    self.fail(
                        format!("{key_path}.value"),
                        "keyframe value must be finite and within coordinate budget",
                    );
                }
                if track.property == Property::Opacity && !(0.0..=1.0).contains(&key.value) {
                    self.fail(
                        format!("{key_path}.value"),
                        "opacity keyframe value must be in [0,1]",
                    );
                }
                if let Err(error) = key.easing.validate() {
                    self.fail(format!("{key_path}.easing"), error);
                }
            }
        }
        // Actual shaped cluster counts determine schedule overflow at font-aware admission.
        // Relative tracks may extend beyond the visible clip; their final pose remains well-defined.
    }

    fn karaoke(
        &mut self,
        karaoke: &Karaoke,
        text: &str,
        audio: Option<&AudioTimeline>,
        path: &str,
    ) {
        for (name, color) in [
            ("before_color", &karaoke.before_color),
            ("active_color", &karaoke.active_color),
            ("after_color", &karaoke.after_color),
        ] {
            if !valid_color(color) {
                self.fail(
                    format!("{path}.{name}"),
                    "RGBA channels must be finite and in [0,1]",
                );
            }
        }
        self.text_bindings = self.text_bindings.saturating_add(karaoke.bindings.len());
        let maximum = self.limits.max_audio_cues.min(100_000);
        if karaoke.bindings.is_empty() || karaoke.bindings.len() > maximum {
            self.fail(
                format!("{path}.bindings"),
                "nonempty karaoke bindings within resource budget required",
            );
            return;
        }
        let Some(audio) = audio else {
            self.fail(
                format!("{path}.clock"),
                "root audio timeline is required for karaoke",
            );
            return;
        };
        let mut spans = Vec::with_capacity(karaoke.bindings.len());
        for (index, binding) in karaoke.bindings.iter().enumerate() {
            let binding_path = format!("{path}.bindings[{index}]");
            let start = binding.byte_start as usize;
            let end = binding.byte_end as usize;
            let slice = if start < end {
                text.get(start..end)
            } else {
                None
            };
            let Some(slice) = slice else {
                self.fail(
                    &binding_path,
                    "binding must be a nonempty UTF-8 byte range within text",
                );
                continue;
            };
            if slice.contains(['\n', '\r']) {
                self.fail(
                    &binding_path,
                    "a karaoke binding cannot cross a hard line ending",
                );
            }
            match audio.word_cues.get(binding.cue_index as usize) {
                None => self.fail(
                    format!("{binding_path}.cue_index"),
                    "unknown root audio word cue",
                ),
                Some(cue) if cue.text != slice => {
                    self.fail(
                        &binding_path,
                        "binding text must exactly match its root audio cue bytes",
                    );
                }
                _ => {}
            }
            spans.push((start, end, index));
        }
        spans.sort_unstable();
        for pair in spans.windows(2) {
            if pair[1].0 < pair[0].1 {
                self.fail(
                    format!("{path}.bindings[{}]", pair[1].2),
                    "karaoke binding byte ranges must not overlap or repeat",
                );
            }
        }
        // Whole shaping-cluster alignment depends on admitted font bytes, never character counts.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ResourceLimits, Scene, migrate_to_v6, migrate_to_v7, schema_json_for_version};
    use serde_json::{Value, json};

    fn scene() -> Scene {
        serde_json::from_value(json!({
            "schema_version":7,"name":"Text contract","width":320,"height":180,
            "fps":{"numerator":60,"denominator":1},"duration_frames":60,
            "background":[0,0,0,0],"fonts":[{"id":"body","path":"font.ttf","family":"Test"}],
            "audio":{"sample_rate":48000,"channels":1,"assets":[],"tracks":[],"word_cues":[
                {"text":"İ","start_sample":0,"end_sample":1000},
                {"text":"İ","start_sample":1000,"end_sample":2000}]},
            "layers":[{"id":"words","color":[1,1,1,1],
                "content":{"type":"text","text":"İ İ","font":"body","size":24,"max_width":300},
                "text_motion":{"unit":"shaped_cluster","tracks":[{"property":"y","keyframes":[
                    {"frame":0,"value":20},{"frame":10,"value":0}]}]},
                "karaoke":{"clock":{"type":"root_audio_word_cues"},
                    "bindings":[{"cue_index":0,"byte_start":0,"byte_end":2},
                        {"cue_index":1,"byte_start":3,"byte_end":5}],
                    "mode":"cluster_sweep","before_color":[0.2,0.2,0.2,1],
                    "active_color":[0,1,0,1],"after_color":[0,1,0,1]}}]
        }))
        .unwrap()
    }

    fn legacy(version: u32) -> Value {
        json!({"schema_version":version,"name":"legacy","width":16,"height":16,
            "fps":{"numerator":60,"denominator":1},"duration_frames":10,
            "background":[0,0,0,0],"fonts":[],"layers":[{"id":"leaf",
                "color":[1,1,1,1],"content":{"type":"circle","radius":2}}]})
    }

    #[test]
    fn legacy_presence_and_nested_version_gates_reject_null_or_default_keys() {
        let defaults = serde_json::to_value(scene()).unwrap();
        for version in 1..=6 {
            let original = legacy(version);
            assert!(
                serde_json::from_value::<Scene>(original.clone())
                    .unwrap()
                    .validate()
                    .is_ok()
            );
            for key in ["text_motion", "karaoke"] {
                for value in [Value::Null, defaults["layers"][0][key].clone()] {
                    let mut wire = original.clone();
                    wire["layers"][0][key] = value.clone();
                    assert!(
                        serde_json::from_value::<Scene>(wire).is_err(),
                        "v{version} {key}"
                    );
                    if version >= 5 {
                        let mut nested = original.clone();
                        nested["compositions"] = json!([{"id":"child","width":16,"height":16,
                            "duration_frames":10,"background":[0,0,0,0],"layers":[original["layers"][0].clone()]}]);
                        nested["compositions"][0]["layers"][0][key] = value;
                        assert!(
                            serde_json::from_value::<Scene>(nested).is_err(),
                            "definition v{version} {key}"
                        );
                    }
                }
            }
        }
        for version in 1..=6 {
            let mut handbuilt = scene();
            handbuilt.schema_version = version;
            assert!(
                handbuilt
                    .validate()
                    .unwrap_err()
                    .iter()
                    .any(|e| e.message.contains("require schema v7"))
            );
        }
    }

    #[test]
    fn strict_text_objects_tags_and_masks_reject_unknown_fields() {
        let original = serde_json::to_value(scene()).unwrap();
        for pointer in [
            "/layers/0/text_motion",
            "/layers/0/karaoke",
            "/layers/0/karaoke/clock",
            "/layers/0/karaoke/bindings/0",
        ] {
            let mut wire = original.clone();
            wire.pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("unexpected".into(), json!(1));
            assert!(serde_json::from_value::<Scene>(wire).is_err(), "{pointer}");
        }
        for (pointer, value) in [
            ("/layers/0/text_motion/unit", json!("character")),
            ("/layers/0/text_motion/order", json!("reading_order")),
            ("/layers/0/text_motion/anchor", json!("moving_center")),
            ("/layers/0/karaoke/mode", json!("continuous_wipe")),
            ("/layers/0/karaoke/clock/type", json!("local_audio")),
        ] {
            let mut wire = original.clone();
            *wire.pointer_mut(pointer).unwrap() = value;
            assert!(serde_json::from_value::<Scene>(wire).is_err(), "{pointer}");
        }
        let mut missing_unit = original.clone();
        missing_unit["layers"][0]["text_motion"]
            .as_object_mut()
            .unwrap()
            .remove("unit");
        assert!(serde_json::from_value::<Scene>(missing_unit).is_err());
        let mut mask = original;
        mask["layers"][0]["mask"] =
            json!({"content":{"type":"circle","radius":1},"text_motion":null});
        assert!(serde_json::from_value::<Scene>(mask).is_err());
    }

    #[test]
    fn feature_defaults_are_explicit_and_absence_preserves_legacy_document_fields() {
        let motion: TextMotion = serde_json::from_value(json!({"unit":"shaped_cluster"})).unwrap();
        assert_eq!(motion.order, ClusterOrder::Logical);
        assert_eq!(motion.anchor, ClusterAnchor::BaselineCenter);
        assert_eq!((motion.start_frame, motion.stagger_frames), (0, 0));
        assert!(motion.tracks.is_empty());
        let old: Scene = serde_json::from_value(legacy(6)).unwrap();
        let upgraded = migrate_to_v7(&old).unwrap();
        let mut serialized = serde_json::to_value(&upgraded).unwrap();
        assert!(serialized["layers"][0].get("text_motion").is_none());
        assert!(serialized["layers"][0].get("karaoke").is_none());
        serialized["schema_version"] = 6.into();
        assert_eq!(serialized, serde_json::to_value(&old).unwrap());
        assert_eq!(migrate_to_v7(&upgraded).unwrap(), upgraded);
        assert!(migrate_to_v6(&upgraded).is_err());
    }

    #[test]
    fn exact_utf8_ranges_and_repeated_cue_text_are_bound_by_index() {
        let good = scene();
        assert!(good.validate().is_ok());
        let mut reverse_bindings = good.clone();
        reverse_bindings.layers[0]
            .karaoke
            .as_mut()
            .unwrap()
            .bindings
            .reverse();
        assert!(reverse_bindings.validate().is_ok());
        for binding in [
            WordBinding {
                cue_index: 0,
                byte_start: 1,
                byte_end: 2,
            },
            WordBinding {
                cue_index: 0,
                byte_start: 2,
                byte_end: 2,
            },
            WordBinding {
                cue_index: 0,
                byte_start: 0,
                byte_end: 6,
            },
            WordBinding {
                cue_index: 2,
                byte_start: 0,
                byte_end: 2,
            },
            WordBinding {
                cue_index: 0,
                byte_start: 2,
                byte_end: 3,
            },
        ] {
            let mut bad = good.clone();
            bad.layers[0].karaoke.as_mut().unwrap().bindings[0] = binding;
            assert!(bad.validate().is_err(), "{binding:?}");
        }
        let mut overlap = good.clone();
        overlap.layers[0].karaoke.as_mut().unwrap().bindings[1] =
            overlap.layers[0].karaoke.as_ref().unwrap().bindings[0];
        assert!(
            overlap
                .validate()
                .unwrap_err()
                .iter()
                .any(|e| e.message.contains("overlap"))
        );
        let mut mismatch = good.clone();
        mismatch.audio.as_mut().unwrap().word_cues[0].text = "I".into();
        assert!(
            mismatch
                .validate()
                .unwrap_err()
                .iter()
                .any(|e| e.message.contains("exactly match"))
        );
        let mut no_audio = good;
        no_audio.audio = None;
        assert!(
            no_audio
                .validate()
                .unwrap_err()
                .iter()
                .any(|e| e.path.ends_with(".clock"))
        );
    }

    #[test]
    fn hard_newline_binding_and_non_text_features_are_rejected_in_definitions_too() {
        let mut newline = scene();
        if let Content::Text { text, .. } = &mut newline.layers[0].content {
            *text = "İ\r\nİ".into();
        }
        newline.audio.as_mut().unwrap().word_cues[0].text = "İ\r\nİ".into();
        newline.layers[0].karaoke.as_mut().unwrap().bindings = vec![WordBinding {
            cue_index: 0,
            byte_start: 0,
            byte_end: 6,
        }];
        assert!(
            newline
                .validate()
                .unwrap_err()
                .iter()
                .any(|e| e.message.contains("hard line"))
        );
        let mut wrong_content = scene();
        wrong_content.layers[0].content = Content::Circle { radius: 1.0 };
        assert!(
            wrong_content
                .validate()
                .unwrap_err()
                .iter()
                .any(|e| e.message.contains("text layer"))
        );
        let mut definitions = scene();
        definitions.compositions.push(crate::Composition {
            font_scope: None,
            id: "lyrics".into(),
            width: 100,
            height: 80,
            duration_frames: 10,
            seed: 0,
            background: [0.0; 4],
            layers: definitions.layers.clone(),
            rig: None,
            pixel_canvas: None,
            camera: None,
        });
        assert!(definitions.validate().is_ok());
        definitions.compositions[0].layers[0].content = Content::Circle { radius: 1.0 };
        assert!(
            definitions
                .validate()
                .unwrap_err()
                .iter()
                .any(|e| e.path == "compositions[0].layers[0]")
        );
    }

    #[test]
    fn motion_validation_reuses_scalar_easing_and_counts_keys_globally() {
        let good = scene();
        for variant in 0..5 {
            let mut bad = good.clone();
            let motion = bad.layers[0].text_motion.as_mut().unwrap();
            match variant {
                0 => motion.tracks.push(motion.tracks[0].clone()),
                1 => motion.tracks[0].keyframes.clear(),
                2 => motion.tracks[0].keyframes[1].frame = 0,
                3 => motion.tracks[0].keyframes[0].value = f64::NAN,
                _ => {
                    motion.tracks[0].property = Property::Opacity;
                    motion.tracks[0].keyframes[0].value = 1.1;
                }
            }
            assert!(bad.validate().is_err(), "variant {variant}");
        }
        let limits = ResourceLimits {
            max_keyframes: 1,
            ..ResourceLimits::default()
        };
        assert!(good.validate_with_limits(&limits).is_err());
        let mut long_relative_track = good.clone();
        long_relative_track.layers[0]
            .text_motion
            .as_mut()
            .unwrap()
            .tracks[0]
            .keyframes[1]
            .frame = 10_000;
        assert!(long_relative_track.validate().is_ok());
    }

    #[test]
    fn palettes_binding_budgets_and_aggregate_definition_bindings_are_checked() {
        let good = scene();
        for color in [
            [-0.1, 0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0, f32::NAN],
            [0.0, 1.1, 0.0, 1.0],
        ] {
            let mut bad = good.clone();
            bad.layers[0].karaoke.as_mut().unwrap().active_color = color;
            assert!(bad.validate().is_err());
        }
        let mut empty = good.clone();
        empty.layers[0].karaoke.as_mut().unwrap().bindings.clear();
        assert!(empty.validate().is_err());
        let mut aggregate = good;
        aggregate.compositions.push(crate::Composition {
            font_scope: None,
            id: "lyrics".into(),
            width: 100,
            height: 80,
            duration_frames: 10,
            seed: 0,
            background: [0.0; 4],
            layers: aggregate.layers.clone(),
            rig: None,
            pixel_canvas: None,
            camera: None,
        });
        let limits = ResourceLimits {
            max_audio_cues: 3,
            ..ResourceLimits::default()
        };
        assert!(
            aggregate
                .validate_with_limits(&limits)
                .unwrap_err()
                .iter()
                .any(|e| e.message.contains("aggregate karaoke"))
        );
    }

    #[test]
    fn schemas_one_through_six_remain_frozen_and_seven_advertises_new_fields() {
        for (version, source) in [
            (1, include_str!("../../../schema/scene-v1.schema.json")),
            (2, include_str!("../../../schema/scene-v2.schema.json")),
            (3, include_str!("../../../schema/scene-v3.schema.json")),
            (4, include_str!("../../../schema/scene-v4.schema.json")),
            (5, include_str!("../../../schema/scene-v5.schema.json")),
            (6, include_str!("../../../schema/scene-v6.schema.json")),
        ] {
            let frozen: Value = serde_json::from_str(source).unwrap();
            assert_eq!(schema_json_for_version(version).unwrap(), frozen);
            assert!(
                frozen["$defs"]["Layer"]["properties"]
                    .get("text_motion")
                    .is_none()
            );
            assert!(
                frozen["$defs"]["Layer"]["properties"]
                    .get("karaoke")
                    .is_none()
            );
        }
        let schema = schema_json_for_version(7).unwrap();
        assert_eq!(schema["properties"]["schema_version"]["const"], 7);
        for key in ["text_motion", "karaoke"] {
            assert!(schema["$defs"]["Layer"]["properties"].get(key).is_some());
        }
        assert_eq!(schema["$defs"]["TextMotion"]["additionalProperties"], false);
        assert_eq!(schema["$defs"]["Karaoke"]["additionalProperties"], false);
        assert_eq!(
            schema["$defs"]["KaraokeClock"]["oneOf"][0]["additionalProperties"],
            false
        );
        assert!(schema_json_for_version(crate::SCHEMA_VERSION + 1).is_err());
    }
}
