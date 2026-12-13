//! Small transactional audio edits preserve large authored cue timelines.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, MAX_EDIT_REQUEST_BYTES,
    apply_edit_operations, parse_edit_request,
};
use rve_scene::{AudioAsset, AudioTrack, AudioWordCue, Scene};

fn fixture() -> Scene {
    let value = serde_json::json!({
        "schema_version":3,"name":"audio-edit","width":64,"height":64,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":150,
        "background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":48000,"channels":2,
            "assets":[{"id":"voice","path":"voice.wav"},{"id":"music","path":"music.wav"}],
            "tracks":[
                {"id":"voice","asset":"voice","start_frame":0,"end_frame":150,"channel_map":[[1,0],[0,1]]},
                {"id":"music","asset":"music","start_frame":0,"end_frame":150,"gain":0.25,"channel_map":[[1,0],[0,1]]}
            ]}
    });
    rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap()
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn track(scene: &Scene, index: usize) -> AudioTrack {
    scene.audio.as_ref().unwrap().tracks[index].clone()
}

#[test]
fn small_track_replacement_preserves_large_cues_and_other_tracks() {
    let mut scene = fixture();
    // Legal cue text alone fills 1 MiB; resending the full timeline exceeds an edit request.
    scene.audio.as_mut().unwrap().word_cues = (0..1024)
        .map(|index| AudioWordCue {
            text: "x".repeat(1024),
            start_sample: index * 2,
            end_sample: index * 2 + 1,
        })
        .collect();
    scene.validate().unwrap();
    let original = scene.clone();
    let full = request(vec![EditOperation::ReplaceAudio {
        audio: Box::new(scene.audio.as_ref().unwrap().clone()),
    }]);
    assert!(serde_json::to_vec(&full).unwrap().len() > MAX_EDIT_REQUEST_BYTES);
    assert!(apply_edit_operations(&scene, &full).is_err());
    let mut voice = track(&scene, 0);
    voice.gain = 0.5;
    voice.source_start_sample = 12;
    voice.source_end_sample = Some(96000);
    voice.fade_in_samples = 240;
    voice.fade_out_samples = 480;
    let edit = request(vec![EditOperation::ReplaceAudioTrack {
        track: Box::new(voice.clone()),
    }]);
    assert!(serde_json::to_vec(&edit).unwrap().len() < 1024);
    let result = apply_edit_operations(&scene, &edit).unwrap();
    let audio = result.audio.as_ref().unwrap();
    assert_eq!(audio.tracks[0], voice);
    assert_eq!(audio.tracks[1], original.audio.as_ref().unwrap().tracks[1]);
    assert_eq!(audio.assets, original.audio.as_ref().unwrap().assets);
    assert_eq!(audio.word_cues, original.audio.as_ref().unwrap().word_cues);
    assert_eq!(result.schema_version, 3);
    assert_eq!(scene, original);
}

#[test]
fn audio_asset_and_track_operations_obey_final_references_and_preserve_ids() {
    let scene = fixture();
    let mut added = track(&scene, 0);
    added.id = "effect".into();
    added.asset = "effect".into();
    let result = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::AddAudioAsset {
                asset: AudioAsset {
                    id: "effect".into(),
                    path: "effect.wav".into(),
                },
            },
            EditOperation::AddAudioTrack {
                track: Box::new(added.clone()),
            },
            EditOperation::ReplaceAudioAsset {
                asset: AudioAsset {
                    id: "effect".into(),
                    path: "replacement.wav".into(),
                },
            },
        ]),
    )
    .unwrap();
    assert_eq!(
        result.audio.as_ref().unwrap().assets[2].path,
        "replacement.wav"
    );
    assert_eq!(result.audio.as_ref().unwrap().tracks[2], added);
    assert!(
        apply_edit_operations(
            &result,
            &request(vec![EditOperation::RemoveAudioAsset {
                id: "effect".into()
            }])
        )
        .is_err()
    );
    // References may be removed in the same transaction; only the final graph is validated.
    let restored = apply_edit_operations(
        &result,
        &request(vec![
            EditOperation::RemoveAudioAsset {
                id: "effect".into(),
            },
            EditOperation::RemoveAudioTrack {
                id: "effect".into(),
            },
        ]),
    )
    .unwrap();
    assert_eq!(restored, scene);
}

#[test]
fn missing_duplicate_invalid_and_unresolved_entries_roll_back() {
    let scene = fixture();
    let original = scene.clone();
    let mut missing = track(&scene, 0);
    missing.id = "missing".into();
    let mut unknown = track(&scene, 0);
    unknown.asset = "absent".into();
    let mut invalid_gain = track(&scene, 0);
    invalid_gain.gain = 17.0;
    let mut invalid_window = track(&scene, 0);
    invalid_window.end_frame = 151;
    let mut valid = track(&scene, 1);
    valid.gain = 0.1;
    for failure in [
        EditOperation::AddAudioTrack {
            track: Box::new(track(&scene, 0)),
        },
        EditOperation::AddAudioAsset {
            asset: scene.audio.as_ref().unwrap().assets[0].clone(),
        },
        EditOperation::ReplaceAudioTrack {
            track: Box::new(missing),
        },
        EditOperation::RemoveAudioTrack {
            id: "missing".into(),
        },
        EditOperation::ReplaceAudioAsset {
            asset: AudioAsset {
                id: "missing".into(),
                path: "x.wav".into(),
            },
        },
        EditOperation::RemoveAudioAsset {
            id: "missing".into(),
        },
        EditOperation::ReplaceAudioTrack {
            track: Box::new(unknown),
        },
        EditOperation::ReplaceAudioTrack {
            track: Box::new(invalid_gain),
        },
        EditOperation::ReplaceAudioTrack {
            track: Box::new(invalid_window),
        },
        EditOperation::RemoveAudioAsset { id: "voice".into() },
    ] {
        assert!(
            apply_edit_operations(
                &scene,
                &request(vec![
                    EditOperation::ReplaceAudioTrack {
                        track: Box::new(valid.clone())
                    },
                    failure,
                ])
            )
            .is_err()
        );
        assert_eq!(scene, original);
    }
    let mut silent = scene.clone();
    silent.audio = None;
    assert!(
        apply_edit_operations(
            &silent,
            &request(vec![EditOperation::AddAudioTrack {
                track: Box::new(valid)
            }])
        )
        .is_err()
    );
}

#[test]
fn targeted_audio_requests_round_trip_strictly() {
    let scene = fixture();
    let edit = request(vec![EditOperation::ReplaceAudioTrack {
        track: Box::new(track(&scene, 0)),
    }]);
    let parsed = parse_edit_request(&serde_json::to_vec(&edit).unwrap()).unwrap();
    assert_eq!(apply_edit_operations(&scene, &parsed).unwrap(), scene);
    let unknown = br#"{"version":1,"operations":[{"type":"remove_audio_track","id":"voice","ignored":true}]}"#;
    assert!(parse_edit_request(unknown).is_err());
}
