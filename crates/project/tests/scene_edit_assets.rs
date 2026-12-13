//! Asset registration composes with layer edits and remains transactional.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_scene::{Asset, AssetKind, Content, FontAsset, Scene};

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn scene() -> Scene {
    rve_scene::parse_scene_bytes(include_bytes!("../../../examples/rig-cue/scene.json")).unwrap()
}

#[test]
fn register_reference_replace_and_remove_asset_in_order() {
    let source = scene();
    let original = source.clone();
    let asset = Asset {
        id: "art".into(),
        path: "assets/art.svg".into(),
        kind: AssetKind::Svg,
    };
    let edited = apply_edit_operations(
        &source,
        &request(vec![
            EditOperation::AddAsset {
                asset: asset.clone(),
            },
            EditOperation::ReplaceLayerContent {
                id: "actor".into(),
                content: Box::new(Content::Svg {
                    asset: "art".into(),
                    width: 32.0,
                    height: 32.0,
                }),
            },
        ]),
    )
    .unwrap();
    assert_eq!(source, original);
    assert_eq!(edited.assets.last(), Some(&asset));
    // Removing a referenced asset must fail final validation and leave the original unchanged.
    assert!(
        apply_edit_operations(
            &edited,
            &request(vec![EditOperation::RemoveAsset { id: "art".into() }])
        )
        .is_err()
    );
    let mut replacement = asset.clone();
    replacement.path = "assets/new.svg".into();
    let changed = apply_edit_operations(
        &edited,
        &request(vec![EditOperation::ReplaceAsset {
            asset: replacement.clone(),
        }]),
    )
    .unwrap();
    assert_eq!(changed.assets.last(), Some(&replacement));
    let detached = apply_edit_operations(
        &changed,
        &request(vec![
            EditOperation::ReplaceLayerContent {
                id: "actor".into(),
                content: Box::new(Content::Circle { radius: 2.0 }),
            },
            EditOperation::RemoveAsset { id: "art".into() },
        ]),
    )
    .unwrap();
    assert!(detached.assets.iter().all(|item| item.id != "art"));
}

#[test]
fn duplicate_missing_and_unsafe_edits_fail_without_mutating_source() {
    let source = scene();
    let original = source.clone();
    let asset = Asset {
        id: "art".into(),
        path: "assets/art.svg".into(),
        kind: AssetKind::Svg,
    };
    for operations in [
        vec![
            EditOperation::AddAsset {
                asset: asset.clone(),
            },
            EditOperation::AddAsset {
                asset: asset.clone(),
            },
        ],
        vec![EditOperation::ReplaceAsset {
            asset: asset.clone(),
        }],
        vec![EditOperation::RemoveAsset {
            id: "missing".into(),
        }],
        vec![EditOperation::AddAsset {
            asset: Asset {
                path: "../art.svg".into(),
                ..asset.clone()
            },
        }],
    ] {
        assert!(apply_edit_operations(&source, &request(operations)).is_err());
        assert_eq!(source, original);
    }
}

#[test]
fn font_registry_edits_are_ordered_and_reject_duplicates() {
    let source = scene();
    let font = FontAsset {
        id: "new-font".into(),
        path: "assets/font.ttf".into(),
        family: "Example".into(),
    };
    let edited = apply_edit_operations(
        &source,
        &request(vec![EditOperation::AddFont { font: font.clone() }]),
    )
    .unwrap();
    assert_eq!(edited.fonts.last(), Some(&font));
    assert!(
        apply_edit_operations(
            &edited,
            &request(vec![EditOperation::AddFont { font: font.clone() }])
        )
        .is_err()
    );
    let mut replacement = font.clone();
    replacement.family = "Revised".into();
    let changed = apply_edit_operations(
        &edited,
        &request(vec![EditOperation::ReplaceFont {
            font: replacement.clone(),
        }]),
    )
    .unwrap();
    assert_eq!(changed.fonts.last(), Some(&replacement));
    let removed = apply_edit_operations(
        &changed,
        &request(vec![EditOperation::RemoveFont {
            id: font.id.clone(),
        }]),
    )
    .unwrap();
    assert!(removed.fonts.iter().all(|item| item.id != font.id));
    assert!(
        apply_edit_operations(
            &removed,
            &request(vec![EditOperation::RemoveFont { id: font.id }])
        )
        .is_err()
    );
}
