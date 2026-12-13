//! Rendered held-pose checks for the two independently configured collage studies.

use rve_render::Renderer;
use rve_scene::parse_scene_bytes;
use std::path::Path;

#[test]
fn both_collages_hold_and_change_only_at_their_declared_boundaries() {
    for input in [
        include_str!("../../../examples/collage-cutout/field.scene.json"),
        include_str!("../../../examples/collage-cutout/signal.scene.json"),
    ] {
        let scene = parse_scene_bytes(input.as_bytes()).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/collage-cutout");
        let mut renderer = Renderer::new(&scene, &root).unwrap();
        let frames: Vec<_> = [0, 17, 18, 23, 24]
            .into_iter()
            .map(|frame| renderer.render(&scene, frame).unwrap().rgba)
            .collect();
        // The second cut moves at 18 while the first remains held until 24.
        assert_eq!(frames[0], frames[1]);
        assert_ne!(frames[1], frames[2]);
        assert_eq!(frames[2], frames[3]);
        assert_ne!(frames[3], frames[4]);
    }
}
