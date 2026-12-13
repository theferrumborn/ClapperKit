//! UI toggle timing is verified through compiled tracks and actual endpoint pixels.
use rve_project::style::{RecipeRequest, compile, parse_definition};
use rve_render::{Frame, Renderer};
use std::path::Path;

fn pixel(frame: &Frame, x: u32, y: u32) -> &[u8] {
    let offset = ((y * frame.width + x) * 4) as usize;
    &frame.rgba[offset..offset + 4]
}

#[test]
fn toggle_state_windows_progress_and_spring_motion_follow_request_events() {
    let definition = parse_definition(include_bytes!(
        "../../../presets/recipes/focus-switch-v1.json"
    ))
    .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/focus-switch");
    let mut themes = Vec::new();
    for bytes in [
        include_bytes!("../../../examples/focus-switch/studio.request.json").as_slice(),
        include_bytes!("../../../examples/focus-switch/pace.request.json").as_slice(),
    ] {
        let request: RecipeRequest = serde_json::from_slice(bytes).unwrap();
        let result = compile(&definition, &request).unwrap();
        let on = request.timeline.events["on_settle"];
        let off = request.timeline.events["off_settle"];
        let find = |role: &str| {
            result
                .scene
                .layers
                .iter()
                .find(|layer| layer.id.ends_with(&format!(".{role}")))
                .unwrap()
        };
        assert_eq!(find("idle-before").end_frame, Some(on));
        assert_eq!(find("active").start_frame, on);
        assert_eq!(find("active").end_frame, Some(off));
        assert_eq!(find("idle-after").start_frame, off);
        let mut renderer = Renderer::new(&result.scene, &root).unwrap();
        let resting = renderer.render(&result.scene, 0).unwrap();
        let enabled = renderer.render(&result.scene, on).unwrap();
        let returned = renderer.render(&result.scene, off).unwrap();
        // Circle centers stay well inside coverage and exclude the state-label typography.
        assert_eq!(pixel(&resting, 58, 122), pixel(&enabled, 115, 122));
        assert_ne!(pixel(&resting, 58, 122), pixel(&enabled, 58, 122));
        assert_eq!(returned, resting);
        assert_eq!(renderer.render(&result.scene, on).unwrap(), enabled);
        let progress = renderer
            .render(&result.scene, request.timeline.events["off_start"])
            .unwrap();
        assert_ne!(pixel(&enabled, 250, 136), pixel(&progress, 250, 136));
        let moving = renderer
            .render(&result.scene, request.timeline.events["on_start"] + 3)
            .unwrap();
        assert_ne!(moving, resting);
        assert_ne!(moving, enabled);
        themes.push(enabled);
        let mut invalid = request.clone();
        invalid.timeline.events.remove("on_settle");
        assert!(compile(&definition, &invalid).is_err());
        let mut invalid = request;
        invalid.timeline.events.insert("off_start".into(), 1);
        assert!(compile(&definition, &invalid).is_err());
    }
    assert_ne!(themes[0], themes[1]);
}
