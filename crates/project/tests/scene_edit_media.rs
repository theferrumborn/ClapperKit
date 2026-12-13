//! Media-oriented scene edits stay ordered, structurally valid, and transactional.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_scene::{AudioAsset, AudioTimeline, AudioTrack, AudioWordCue, Content, Scene};

fn fixture() -> Scene {
    // This checked-in fixture exercises a real typed scene with audio, cues, and a layer.
    rve_scene::parse_scene_bytes(include_bytes!("../../../examples/rig-cue/scene.json")).unwrap()
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn replacement_audio(end_frame: u64, cue_end_sample: u64, path: &str) -> AudioTimeline {
    AudioTimeline {
        sample_rate: 48_000,
        channels: 1,
        // Structural edit validation checks safe relative paths, not whether media bytes exist.
        assets: vec![AudioAsset {
            id: "voice".into(),
            path: path.into(),
        }],
        tracks: vec![AudioTrack {
            id: "narration".into(),
            asset: "voice".into(),
            start_frame: 0,
            end_frame,
            source_start_sample: 0,
            source_end_sample: None,
            gain: 1.0,
            fade_in_samples: 0,
            fade_out_samples: 0,
            looped: false,
            channel_map: vec![vec![1.0]],
            playback_rate: None,
            transition: None,
        }],
        word_cues: vec![AudioWordCue {
            text: "hello".into(),
            start_sample: 100,
            end_sample: cue_end_sample,
        }],
    }
}

#[test]
fn ordered_content_window_duration_and_audio_edits_preserve_schema_and_source() {
    let scene = fixture();
    let original = scene.clone();
    let audio = replacement_audio(15, 12_000, "media/not-present.wav");

    let edited = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::SetDuration {
                duration_frames: 15,
            },
            EditOperation::SetLayerWindow {
                id: "actor".into(),
                start_frame: 2,
                end_frame: Some(12),
            },
            EditOperation::ReplaceLayerContent {
                id: "actor".into(),
                content: Box::new(Content::Rect {
                    width: 24.0,
                    height: 16.0,
                    radius: 2.0,
                }),
            },
            EditOperation::ReplaceAudio {
                audio: Box::new(audio.clone()),
            },
        ]),
    )
    .unwrap();

    assert_eq!(edited.schema_version, scene.schema_version);
    assert_eq!(edited.duration_frames, 15);
    assert_eq!(edited.layers[0].start_frame, 2);
    assert_eq!(edited.layers[0].end_frame, Some(12));
    assert_eq!(
        edited.layers[0].content,
        Content::Rect {
            width: 24.0,
            height: 16.0,
            radius: 2.0,
        }
    );
    assert_eq!(edited.audio, Some(audio));
    // The original scene remains byte-for-byte equivalent as a typed value after the edit.
    assert_eq!(scene, original);
}

#[test]
fn edits_with_missing_media_bytes_are_structurally_accepted() {
    let scene = fixture();
    let edited = apply_edit_operations(
        &scene,
        &request(vec![EditOperation::ReplaceAudio {
            audio: Box::new(replacement_audio(
                10,
                200,
                "assets/audio-does-not-exist.wav",
            )),
        }]),
    )
    .unwrap();

    assert_eq!(
        edited.audio.unwrap().assets[0].path,
        "assets/audio-does-not-exist.wav"
    );
    // File existence and decodability belong to CLI validate_inputs, not this structural API.
}

#[test]
fn replacement_content_requires_a_declared_asset_reference() {
    let scene = fixture();
    let original = scene.clone();

    let result = apply_edit_operations(
        &scene,
        &request(vec![EditOperation::ReplaceLayerContent {
            id: "actor".into(),
            content: Box::new(Content::Svg {
                asset: "missing-artwork".into(),
                width: 32.0,
                height: 32.0,
            }),
        }]),
    );

    assert!(result.is_err());
    assert_eq!(scene, original);
}

#[test]
fn unsafe_audio_paths_and_cues_outside_new_duration_are_rejected_transactionally() {
    let scene = fixture();
    let original = scene.clone();

    let unsafe_path = apply_edit_operations(
        &scene,
        &request(vec![EditOperation::ReplaceAudio {
            audio: Box::new(replacement_audio(10, 200, "../private.wav")),
        }]),
    );
    assert!(unsafe_path.is_err());
    assert_eq!(scene, original);

    // Shortening the scene below a cue's end sample fails final scene validation.
    let invalid_cue_window = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::SetDuration { duration_frames: 5 },
            EditOperation::ReplaceAudio {
                audio: Box::new(replacement_audio(5, 12_000, "media/voice.wav")),
            },
        ]),
    );
    assert!(invalid_cue_window.is_err());
    assert_eq!(scene, original);
}

#[test]
fn invalid_final_duration_rolls_back_prior_window_and_content_operations() {
    let scene = fixture();
    let original = scene.clone();

    let result = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::SetLayerWindow {
                id: "actor".into(),
                start_frame: 1,
                end_frame: Some(8),
            },
            EditOperation::ReplaceLayerContent {
                id: "actor".into(),
                content: Box::new(Content::Circle { radius: 4.0 }),
            },
            EditOperation::SetDuration { duration_frames: 5 },
        ]),
    );

    assert!(result.is_err());
    assert_eq!(scene, original);
}

#[test]
fn audio_can_be_removed_and_remove_without_audio_is_an_error() {
    let scene = fixture();
    let original = scene.clone();
    let without_audio =
        apply_edit_operations(&scene, &request(vec![EditOperation::RemoveAudio {}])).unwrap();
    assert!(without_audio.audio.is_none());
    assert_eq!(scene, original);

    let mut silent_scene = scene.clone();
    silent_scene.audio = None;
    let silent_original = silent_scene.clone();
    let result = apply_edit_operations(
        &silent_scene,
        &request(vec![
            EditOperation::SetDuration {
                duration_frames: 12,
            },
            EditOperation::RemoveAudio {},
        ]),
    );
    assert!(result.is_err());
    assert_eq!(silent_scene, silent_original);
}
