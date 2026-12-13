//! Caption text is fitted in owner-local coordinates before its panel moves.
use rve_project::{
    Project,
    style::{
        CaptionSequenceLayout, RecipeRequest, caption_layout_in_safe_area, compile,
        prepare_caption_fits, prepare_caption_sequence,
    },
    text_box::{StaticTextBoxEdit, TextBoxAlign, prepare_static_text_boxes},
};
use rve_render::{Backend, Renderer};
use rve_scene::Content;
use std::{fs, path::PathBuf};

#[test]
fn caption_batch_fits_actual_ink_through_linear_panel_motion_and_is_atomic() {
    let source_layout: CaptionSequenceLayout = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.layout.json"
    ))
    .unwrap();
    // Exercise both the existing layout and the CLI's normalized safe-area result.
    for (width, height, safe) in [
        (320, 180, false),
        (240, 300, false),
        (320, 180, true),
        (240, 300, true),
    ] {
        let safe_area = [0.1, 0.08, 0.75, 0.8];
        let layout = if safe {
            caption_layout_in_safe_area(&source_layout, safe_area).unwrap()
        } else {
            source_layout.clone()
        };
        let definition = prepare_caption_sequence(&layout).unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../examples/caption-sequence/windows.request.json"
        ))
        .unwrap();
        value["canvas"]["width"] = width.into();
        value["canvas"]["height"] = height.into();
        for slot in ["a", "b", "c", "d"] {
            value["content"]["text"][slot] = format!(
                "{slot}: many words fit inside this panel\n\nwith an intentional blank line"
            )
            .into();
        }
        let request: RecipeRequest = serde_json::from_value(value).unwrap();
        let compiled = compile(&definition, &request).unwrap().scene;
        let mut scene = rve_scene::migrate_to_v20(&compiled).unwrap();
        // These are standalone authoring edits; recipe ownership is explicitly detached.
        scene.authoring = None;
        scene.authoring_instances.clear();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!("caption-fit-{}-{width}-{safe}", std::process::id()));
        fs::create_dir_all(root.join("assets/fonts")).unwrap();
        fs::write(
            root.join("assets/fonts/NotoSans-Regular.ttf"),
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
        )
        .unwrap();
        fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
        let project = Project::open(&root.join("scene.json")).unwrap();
        let rectangle = [
            f64::from(width) * (layout.x + layout.padding_x),
            f64::from(height) * layout.padding_y,
            f64::from(width) * (layout.width - 2.0 * layout.padding_x),
            f64::from(height) * (layout.height - 2.0 * layout.padding_y),
        ];
        let edits: Vec<_> = scene
            .compositions
            .iter()
            .map(|owner| {
                let text = owner
                    .layers
                    .iter()
                    .find(|layer| matches!(layer.content, Content::Text { .. }))
                    .unwrap();
                StaticTextBoxEdit {
                    composition: Some(owner.id.clone()),
                    layer_id: text.id.clone(),
                    rectangle,
                    min_size: 3.0,
                    max_size: 40.0,
                    steps: 32,
                    alignment: [TextBoxAlign::Center; 2],
                }
            })
            .collect();
        assert_eq!(edits.len(), 4);
        let fitted = prepare_static_text_boxes(&project, &edits).unwrap();
        let automated = prepare_caption_fits(
            &project,
            &layout,
            &request,
            3.0,
            40.0,
            32,
            [TextBoxAlign::Center; 2],
        )
        .unwrap();
        // Automatic semantic lookup must reproduce the existing explicit owner-local batch.
        assert_eq!(automated.scene, fitted.scene);
        assert_eq!(automated.fits.len(), layout.captions.len());
        let mut stale_request = request.clone();
        stale_request
            .content
            .text
            .insert("a".into(), "changed source".into());
        assert!(
            prepare_caption_fits(
                &project,
                &layout,
                &stale_request,
                3.0,
                40.0,
                32,
                [TextBoxAlign::Center; 2]
            )
            .is_err()
        );
        assert!(
            prepare_caption_fits(
                &project,
                &layout,
                &request,
                100.0,
                110.0,
                4,
                [TextBoxAlign::Center; 2]
            )
            .is_err()
        );
        assert_eq!(project.scene, scene);
        assert_eq!(fitted.fits.len(), 4);
        assert_eq!(fitted.scene.layers, scene.layers);
        assert!(fitted.fits.iter().all(|fit| fit.font_size < 40.0));
        // Remove panels and the root matte so only caption ink contributes alpha.
        let mut text_scene = fitted.scene;
        text_scene.background = [0.0; 4];
        for owner in &mut text_scene.compositions {
            owner
                .layers
                .retain(|layer| matches!(layer.content, Content::Text { .. }));
        }
        let mut renderer =
            Renderer::new_with_inputs(&text_scene, project.render_inputs.clone(), Backend::Cpu)
                .unwrap();
        let mut painted = 0;
        for frame in 0..120 {
            let image = renderer.render(&text_scene, frame).unwrap();
            let active = (0..4).find(|index| {
                let start = index * 30;
                frame >= start && frame < start + 28
            });
            let mut frame_ink = 0usize;
            for (index, pixel) in image.rgba.chunks_exact(4).enumerate() {
                if pixel[3] == 0 {
                    continue;
                }
                painted += 1;
                frame_ink += 1;
                let local = frame - active.expect("ink outside caption window") * 30;
                let y_fraction = if local < 6 {
                    layout.y + layout.entrance_distance * (1.0 - local as f64 / 6.0)
                } else if local < 20 {
                    layout.y
                } else {
                    layout.y - layout.exit_distance * ((local - 20) as f64 / 8.0)
                };
                let x = (index % width as usize) as f64;
                let y = (index / width as usize) as f64;
                // Verify actual nontransparent ink throughout motion, not just the panel box.
                if safe {
                    let [left, top, box_width, box_height] = safe_area;
                    assert!(x >= (left * f64::from(width)).floor());
                    assert!(x < ((left + box_width) * f64::from(width)).ceil());
                    assert!(y >= (top * f64::from(height)).floor());
                    assert!(y < ((top + box_height) * f64::from(height)).ceil());
                }
                let top = y_fraction * f64::from(height) + rectangle[1];
                assert!(
                    x >= rectangle[0].floor() && x < (rectangle[0] + rectangle[2]).ceil(),
                    "x={x}"
                );
                assert!(
                    y >= top.floor() && y < (top + rectangle[3]).ceil(),
                    "frame={frame} y={y} top={top}"
                );
            }
            // Every active caption must paint on each positive-opacity frame,
            // so an empty caption cannot pass solely on another caption's ink.
            if let Some(caption) = active {
                let local = frame - caption * 30;
                if local > 0 {
                    assert!(frame_ink > 0, "caption={caption} frame={frame} has no ink");
                }
            }
        }
        assert!(painted > 100);
        // A late failed fit must leave the captured input untouched.
        let mut bad = edits.clone();
        bad[3].layer_id = "missing".into();
        assert!(prepare_static_text_boxes(&project, &bad).is_err());
        assert_eq!(project.scene, scene);
        let mut duplicate = edits.clone();
        duplicate[3] = edits[0].clone();
        assert!(prepare_static_text_boxes(&project, &duplicate).is_err());
        assert!(prepare_static_text_boxes(&project, &[]).is_err());
        assert!(prepare_static_text_boxes(&project, &vec![edits[0].clone(); 17]).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
