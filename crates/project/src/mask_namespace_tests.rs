//! Cache dependencies must follow the same independently addressed source and mask plans.

use super::*;

#[test]
fn vector_mask_cache_and_pixels_remain_independent_of_the_child_mask_name() {
    let root = std::env::temp_dir().join(format!(
        "rve-mask-namespace-{}-{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("scene.json");
    let vector = |width| {
        json!({"type":"vector","shape":{"source":{"type":"inline",
        "path":{"fill_rule":"non_zero","commands":[{"type":"move","to":[0,0]},
        {"type":"line","to":[width,0]},{"type":"line","to":[width,32]},
        {"type":"line","to":[0,32]},{"type":"close"}]}}}})
    };
    let scene = json!({"schema_version":10,"name":"Original cache namespace probe",
        "width":32,"height":32,"fps":{"numerator":30,"denominator":1},"duration_frames":1,
        "seed":9,"background":[0,0,0,0],"fonts":[],"layers":[{"id":"instance",
            "content":{"type":"composition","composition":"child"},"color":[1,1,1,1],
            "mask":{"content":vector(16),"transform":{"x":16}}}],
        "compositions":[{"id":"child","width":32,"height":32,"duration_frames":1,
            "background":[0,0,0,0],"layers":[{"id":"mask","content":vector(32),"color":[1,0,0,1]}]}]});
    fs::write(&path, serde_json::to_vec(&scene).unwrap()).unwrap();
    let mut project = Project::open(&path).unwrap();
    let cache = FrameCache::new(&root, 16_384).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let prepared = renderer.prepare_frame(&project.scene, 0).unwrap();
    let right_key = cache
        .key_with_prepared(&project, &prepared, "cpu-mask-regression")
        .unwrap();
    let right = renderer.render_prepared(&project.scene, &prepared).unwrap();
    cache.store(&right_key, &right).unwrap();
    assert_eq!(
        cache.load(&right_key, 32, 32).unwrap().unwrap().rgba,
        right.rgba
    );
    drop(prepared);
    let set_mask_width = |project: &mut Project, width: f64| {
        let Content::Vector { shape } = &mut project.scene.layers[0].mask.as_mut().unwrap().content
        else {
            unreachable!()
        };
        let rve_scene::VectorSource::Inline { path } = &mut shape.source else {
            unreachable!()
        };
        for command in &mut path.commands {
            if let rve_scene::vector::PathCommand::Line { to } = command
                && to[0] > 0.0
            {
                to[0] = width;
            }
        }
    };
    // Editing only mask geometry must invalidate pixels even though its affine is unchanged.
    set_mask_width(&mut project, 8.0);
    let prepared = renderer.prepare_frame(&project.scene, 0).unwrap();
    let narrow_key = cache
        .key_with_prepared(&project, &prepared, "cpu-mask-regression")
        .unwrap();
    assert_ne!(right_key, narrow_key);
    let narrow = renderer.render_prepared(&project.scene, &prepared).unwrap();
    for (index, pixel) in narrow.rgba.chunks_exact(4).enumerate() {
        assert_eq!(
            pixel,
            if (16..24).contains(&(index % 32)) {
                &[255, 0, 0, 255]
            } else {
                &[0; 4]
            }
        );
    }
    drop(prepared);
    set_mask_width(&mut project, 16.0);
    project.scene.layers[0].mask.as_mut().unwrap().transform.x = 0.0;
    let prepared = renderer.prepare_frame(&project.scene, 0).unwrap();
    let left_key = cache
        .key_with_prepared(&project, &prepared, "cpu-mask-regression")
        .unwrap();
    assert_ne!(right_key, left_key);
    let left = renderer.render_prepared(&project.scene, &prepared).unwrap();
    for (index, (a, b)) in right
        .rgba
        .chunks_exact(4)
        .zip(left.rgba.chunks_exact(4))
        .enumerate()
    {
        // Every row is an exact partition: moving the half-width mask swaps the visible half.
        let right_half = index % 32 >= 16;
        assert_eq!(
            a,
            if right_half {
                &[255, 0, 0, 255]
            } else {
                &[0; 4]
            }
        );
        assert_eq!(
            b,
            if right_half {
                &[0; 4]
            } else {
                &[255, 0, 0, 255]
            }
        );
    }
    fs::remove_dir_all(root).unwrap();
}
