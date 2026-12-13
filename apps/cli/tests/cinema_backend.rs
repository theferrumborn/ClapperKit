//! Exercise the same composition renderer used by the export frame source.
use rve_compose::{prelude::*, scene::scene3d::MeshSource3d};
use rve_render::{Backend, Renderer, RendererInputs};
#[test]
fn cinema_composites_overlays_and_seeks_without_raster_fallback() {
    let mut stage = Stage::studio(64, 48).object(
        "glass",
        MeshSource3d::UvSphere {
            radius: 0.5,
            longitudes: 16,
            latitudes: 10,
        },
        Finish::Sapphire,
        [0.4, 0., 0.],
    );
    stage.0.materials[0].pbr.as_mut().unwrap().absorption_rgb = [1., 0., 2.];
    let stage = stage
        .lens(35., None)
        .orbit([0.; 3], 3., 10., [-55., 55.], 3)
        .unwrap();
    let scene = Film::new(64, 48, 24, 4)
        .add(stage.layer("test-3d"))
        .add(Layer::rect(
            "overlay",
            0.,
            0.,
            8.,
            8.,
            Color([1., 0., 0., 1.]),
        ))
        .validated_scene()
        .unwrap();
    let mut cinema =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cinema).unwrap();
    let mut raster =
        Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
    let last = cinema.render(&scene, 3).unwrap();
    let first = cinema.render(&scene, 0).unwrap();
    assert_eq!(&first.rgba[..4], &[255, 0, 0, 255]);
    assert_ne!(first.rgba, last.rgba);
    assert_ne!(first.rgba, raster.render(&scene, 0).unwrap().rgba);
    assert_eq!(last.rgba, cinema.render(&scene, 3).unwrap().rgba);
}
