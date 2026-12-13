//! Actual CLI compilation and full-canvas CPU checks for linked cross-dissolves.
use rve_project::Project;
use rve_render::{Frame, Renderer};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn run(args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write(root: &Path, name: &str, value: &Value) -> String {
    let path = root.join(name);
    fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
    path.to_str().unwrap().to_owned()
}

#[test]
fn linked_shots_dissolve_without_background_dip() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("story-xfade-{}", std::process::id()));
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::copy(
        base.join("examples/collage-recipes/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/font.ttf"),
    )
    .unwrap();
    // Opaque independent red and blue source images make a dark transition observable.
    for (name, color) in [("red", [255, 0, 0, 255]), ("blue", [0, 0, 255, 255])] {
        Frame {
            width: 8,
            height: 8,
            rgba: color.repeat(64),
        }
        .save_png(root.join(format!("assets/{name}.png")))
        .unwrap();
    }
    let shot = |role: &str, asset: &str, start: &str, enter: &str, exit: &str, end: &str| {
        json!({
        "shot":{"role":role,"asset":asset,"caption_slot":role,"matte_token":"matte",
            "start_event":start,"enter_end_event":enter,"exit_start_event":exit,"end_event":end},
        "source_size":[8,8],"poses":[{"frame":0,"zoom":1,"alignment":[0.5,0.5]},
            {"frame":5,"zoom":1,"alignment":[0.5,0.5]}]})
    };
    let eased = json!({"version":3,"motion":{"version":2,"caption":[0.1,0.9,0.8],"font_size":0.04,
        "shots":[shot("one","red","start","enter","dissolve","joined"),
                 shot("two","blue","dissolve","joined","exit","end")]},"easing":["linear","linear"]});
    let mut request = json!({"authoring_version":1,"recipe":{"id":"storyboard-shots","revision":3},
        "instance_id":"story","name":"Crossfade check","canvas":{"width":32,"height":32,"fps":{"numerator":30,"denominator":1}},
        "timeline":{"duration_frames":55,"events":{"start":0,"enter":5,"dissolve":20,"joined":30,"exit":45,"end":50}},
        "content":{"text":{"one":"A","two":"B"}},"theme":{"background":[0,0,0,1],"matte":[0,0,0,1],
        "image":[1,1,1,1],"ink":[1,1,1,1]},"parameters":{},"seed":1,
        "fonts":[{"id":"sans","path":"assets/font.ttf","family":"Noto Sans"}],
        "assets":[{"id":"red","path":"assets/red.png","kind":"png"},{"id":"blue","path":"assets/blue.png","kind":"png"}]});
    let mut middle = Vec::new();
    for (name, revision, layout) in [
        ("old", 3, eased.clone()),
        ("cross", 4, json!({"version":4,"eased":eased})),
    ] {
        request["recipe"]["revision"] = revision.into();
        let layout = write(&root, &format!("{name}.layout.json"), &layout);
        let request = write(&root, &format!("{name}.request.json"), &request);
        let definition = root.join(format!("{name}.definition.json"));
        let scene = root.join(format!("{name}.scene.json"));
        let preview = root.join(format!("{name}.png"));
        run(&[
            "styles",
            "storyboard",
            &layout,
            "--output",
            definition.to_str().unwrap(),
        ]);
        run(&[
            "styles",
            "compile",
            definition.to_str().unwrap(),
            &request,
            "--output",
            scene.to_str().unwrap(),
        ]);
        run(&[
            "preview",
            scene.to_str().unwrap(),
            "--backend",
            "cpu",
            "--frame",
            "25",
            "--no-cache",
            "--output",
            preview.to_str().unwrap(),
        ]);
        let project = Project::open(&scene).unwrap();
        let mut renderer = Renderer::new_with_inputs(
            &project.scene,
            project.render_inputs.clone(),
            rve_render::Backend::Cpu,
        )
        .unwrap();
        let frame = renderer.render(&project.scene, 25).unwrap();
        middle.push(frame.rgba[(16 * 32 + 16) * 4..(16 * 32 + 16) * 4 + 4].to_vec());
        if name == "cross" {
            for (tick, expected) in [(20, [255, 0, 0, 255]), (30, [0, 0, 255, 255])] {
                let frame = renderer.render(&project.scene, tick).unwrap();
                assert_eq!(
                    &frame.rgba[(16 * 32 + 16) * 4..(16 * 32 + 16) * 4 + 4],
                    &expected
                );
            }
        }
    }
    // Linear-light midpoint is approximately sRGB 188 for each half, rather than a 25% red dip.
    assert!((186..=190).contains(&middle[1][0]) && (186..=190).contains(&middle[1][2]));
    assert!(middle[0][0] + 30 < middle[1][0]);
    assert_eq!(middle[1][3], 255);
    // Retain the original source and published scenes only for explicit media evidence.
    if std::env::var_os("RVE_STORY_CROSSFADE_KEEP").is_some() {
        println!("storyboard crossfade fixture: {}", root.display());
    } else {
        fs::remove_dir_all(root).unwrap();
    }
}
