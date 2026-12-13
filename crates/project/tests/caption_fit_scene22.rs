//! Caption fitting preserves Scene22 and rejects edits to its compiled source.
use rve_project::{
    Project,
    style::{
        CaptionSequenceLayout, RecipeRequest, compile, prepare_caption_fits,
        prepare_caption_sequence,
    },
    text_box::TextBoxAlign,
};
use rve_scene::Content;
use std::{fs, path::PathBuf};

fn caption_source() -> (CaptionSequenceLayout, RecipeRequest, rve_scene::Scene) {
    let layout: CaptionSequenceLayout = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.layout.json"
    ))
    .unwrap();
    let request: RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.request.json"
    ))
    .unwrap();
    let definition = prepare_caption_sequence(&layout).unwrap();
    let compiled = compile(&definition, &request).unwrap();
    let scene = rve_scene::migrate_to_v22(&compiled.scene).unwrap();
    (layout, request, scene)
}

fn open_scene_project(scene: &rve_scene::Scene, suffix: &str) -> (Project, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "caption-fit-scene22-{}-{suffix}",
            std::process::id()
        ));
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::write(
        root.join("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    fs::write(root.join("scene.json"), serde_json::to_vec(scene).unwrap()).unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    (project, root)
}

#[test]
fn migrated_scene22_caption_source_fits_and_rejects_tampering() {
    let (layout, request, scene) = caption_source();
    assert_eq!(scene.schema_version, 22);

    let (project, root) = open_scene_project(&scene, "valid");
    let original = project.scene.clone();
    let fitted = prepare_caption_fits(
        &project,
        &layout,
        &request,
        3.0,
        40.0,
        32,
        [TextBoxAlign::Center; 2],
    )
    .expect("unmodified migrated caption source should fit");
    assert_eq!(fitted.scene.schema_version, 22);
    assert_eq!(fitted.fits.len(), layout.captions.len());
    assert!(fitted.fits.iter().all(|fit| fit.font_size >= 3.0));
    assert_eq!(project.scene, original);

    // Changing one caption in a separately parsed Scene22 document invalidates exact matching.
    let mut tampered_scene = project.scene.clone();
    let text_layer = tampered_scene
        .compositions
        .iter_mut()
        .flat_map(|owner| &mut owner.layers)
        .find(|layer| matches!(&layer.content, Content::Text { .. }))
        .expect("compiled caption text layer");
    if let Content::Text { text, .. } = &mut text_layer.content {
        text.push_str(" (tampered)");
    }
    let tampered_path = root.join("tampered-scene.json");
    fs::write(&tampered_path, serde_json::to_vec(&tampered_scene).unwrap()).unwrap();
    let tampered_project = Project::open(&tampered_path).unwrap();
    assert!(
        prepare_caption_fits(
            &tampered_project,
            &layout,
            &request,
            3.0,
            40.0,
            32,
            [TextBoxAlign::Center; 2],
        )
        .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn current_caption_source_fits_and_rejects_tampering() {
    let (layout, request, scene22) = caption_source();
    // Match the current schema emitted by the CLI for new caption projects.
    let current = rve_scene::migrate_to_v35(&scene22).unwrap();
    let (project, root) = open_scene_project(&current, "current");
    let fit = |project: &Project| {
        prepare_caption_fits(
            project,
            &layout,
            &request,
            3.0,
            40.0,
            32,
            [TextBoxAlign::Center; 2],
        )
    };
    let fitted = fit(&project).unwrap();
    assert_eq!(fitted.scene.schema_version, rve_scene::SCHEMA_VERSION);
    assert_eq!(fitted.fits.len(), layout.captions.len());
    let mut tampered = project.scene.clone();
    let layer = tampered
        .compositions
        .iter_mut()
        .flat_map(|owner| &mut owner.layers)
        .find(|layer| matches!(layer.content, Content::Text { .. }))
        .unwrap();
    if let Content::Text { text, .. } = &mut layer.content {
        text.push_str(" (tampered)");
    }
    let path = root.join("tampered-current.json");
    fs::write(&path, serde_json::to_vec(&tampered).unwrap()).unwrap();
    assert!(fit(&Project::open(&path).unwrap()).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn migrated_scene23_caption_fit_preserves_version_and_rejects_tampering() {
    let (layout, request, scene22) = caption_source();
    let scene = rve_scene::migrate_to_v23(&scene22).unwrap();
    let (project, root) = open_scene_project(&scene, "v23");
    let original = project.scene.clone();
    let fitted = prepare_caption_fits(
        &project,
        &layout,
        &request,
        3.0,
        40.0,
        32,
        [TextBoxAlign::Center; 2],
    )
    .unwrap();
    assert_eq!(fitted.scene.schema_version, 23);
    assert_eq!(fitted.fits.len(), layout.captions.len());
    assert_eq!(project.scene, original);
    // An exact Scene23 parse must not allow stale caption text to pass source matching.
    let mut changed = project.scene.clone();
    let text = changed
        .compositions
        .iter_mut()
        .flat_map(|owner| &mut owner.layers)
        .find_map(|layer| match &mut layer.content {
            Content::Text { text, .. } => Some(text),
            _ => None,
        })
        .unwrap();
    text.push_str(" changed");
    let changed_path = root.join("changed.json");
    fs::write(&changed_path, serde_json::to_vec(&changed).unwrap()).unwrap();
    let changed = Project::open(&changed_path).unwrap();
    assert!(
        prepare_caption_fits(
            &changed,
            &layout,
            &request,
            3.0,
            40.0,
            32,
            [TextBoxAlign::Center; 2]
        )
        .is_err()
    );
    // A nearby but unrelated exact value is not accepted as a tolerance match.
    let mut numeric = project.scene.clone();
    let value = &mut numeric.compositions[0].layers[1].transform.y;
    *value = f64::from_bits(value.to_bits() + 4);
    let numeric_path = root.join("numeric-changed.json");
    fs::write(&numeric_path, serde_json::to_vec(&numeric).unwrap()).unwrap();
    let numeric = Project::open(&numeric_path).unwrap();
    assert!(
        prepare_caption_fits(
            &numeric,
            &layout,
            &request,
            3.0,
            40.0,
            32,
            [TextBoxAlign::Center; 2]
        )
        .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}
