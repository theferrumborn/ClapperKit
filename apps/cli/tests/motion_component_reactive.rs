//! Verify per-instance reactive clocks for reused and nested component scenes.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn definition<'a>(document: &'a Value, mut id: &'a str) -> &'a Value {
    loop {
        let item = document["compositions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap();
        if id.starts_with("motion-playback-") {
            id = item["layers"][0]["content"]["composition"]
                .as_str()
                .unwrap();
        } else {
            return item;
        }
    }
}

#[test]
fn reusable_components_use_each_instances_global_audio_clock() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base.join(".tmp").join(format!(
        "reactive-components-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("examples/collage-cutout/assets/fonts/NotoSans-Regular.ttf"),
        root.join("font.ttf"),
    )
    .unwrap();
    let tick = |f: u64| f * 48000 * 1001 / 30000;
    let frames = tick(20) as u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&48000_u32.to_le_bytes());
    wav.extend_from_slice(&96000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(frames * 2).to_le_bytes());
    for frame in 0..20 {
        for _ in tick(frame)..tick(frame + 1) {
            wav.extend_from_slice(&((frame * 1300) as i16).to_le_bytes());
        }
    }
    fs::write(root.join("analysis.wav"), &wav).unwrap();
    let recipe = json!({"format_version":1,"name":"components reactive","width":64,"height":32,
      "fps":{"numerator":30000,"denominator":1001},"background":"#000000",
      "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"Noto Sans"},
      "audio":{"path":"analysis.wav"},"audio_timeline":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"analysis.wav"}],
        "tracks":[{"id":"sound","asset":"a","start_frame":0,"end_frame":20,"channel_map":[[1]]}],"word_cues":[]},
      "components":[{"id":"box","width":24,"height":24,"duration_frames":12,"elements":[
        {"id":"tile","kind":"rect","x":0,"y":0,"width":10,"height":10,"color":"#ffffff","reactive":{"property":"scale_x","amount":0.5}}]},
        {"id":"outer","width":24,"height":24,"duration_frames":12,"elements":[
        {"id":"inner","kind":"component","component":"box","x":0,"y":0,"start_frame":2,"end_frame":10,"playback_start_frame":1}]}],
      "scenes":[{"id":"one","duration_frames":12,"elements":[
        {"id":"early","kind":"component","component":"box","x":2,"y":2,"start_frame":0,"end_frame":10},
        {"id":"late","kind":"component","component":"box","x":32,"y":2,"start_frame":4,"end_frame":12,"playback_start_frame":2}]},
        {"id":"two","duration_frames":12,"transition":{"kind":"flash-through-white","frames":4,"ease":"none"},"elements":[
        {"id":"nested","kind":"component","component":"outer","x":2,"y":2,"start_frame":1,"end_frame":11,"playback_start_frame":1},
        {"id":"direct","kind":"component","component":"box","x":32,"y":2,"start_frame":0,"end_frame":12}]}]});
    let source = root.join("motion.json");
    let timeline = root.join("timeline.json");
    fs::write(&source, serde_json::to_vec(&recipe).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["motion", "compile-timeline"])
        .arg(&source)
        .arg("--output")
        .arg(&timeline)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest: Value = serde_json::from_slice(&fs::read(&timeline).unwrap()).unwrap();
    let mut missing = recipe.clone();
    missing.as_object_mut().unwrap().remove("audio");
    let missing_path = root.join("missing.json");
    let missing_out = root.join("missing-timeline.json");
    fs::write(&missing_path, serde_json::to_vec(&missing).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["motion", "compile-timeline"])
        .arg(&missing_path)
        .arg("--output")
        .arg(&missing_out)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("audio.path"));
    assert!(!missing_out.exists());
    let mut parameterized = recipe.clone();
    parameterized["components"][0]["variables"] =
        json!([{"id":"paint","type":"color","default":"#ffffff"}]);
    parameterized["components"][0]["bindings"] =
        json!([{"pointer":"/elements/0/color","variable":"paint"}]);
    parameterized["scenes"][0]["elements"][0]["params"] = json!({"paint":"#ff0000"});
    parameterized["scenes"][0]["elements"][1]["params"] = json!({"paint":"#0000ff"});
    let params_path = root.join("params.json");
    let params_out = root.join("params-timeline.json");
    fs::write(&params_path, serde_json::to_vec(&parameterized).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["motion", "compile-timeline"])
        .arg(&params_path)
        .arg("--output")
        .arg(&params_out)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let params_manifest: Value = serde_json::from_slice(&fs::read(&params_out).unwrap()).unwrap();
    let params_scene: Value = serde_json::from_slice(
        &fs::read(root.join(params_manifest["scenes"][0]["scene"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    let red = definition(
        &params_scene,
        params_scene["layers"][0]["content"]["composition"]
            .as_str()
            .unwrap(),
    );
    let blue = definition(
        &params_scene,
        params_scene["layers"][1]["content"]["composition"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(red["layers"][0]["color"], json!([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(blue["layers"][0]["color"], json!([0.0, 0.0, 1.0, 1.0]));
    let mut combined = recipe.clone();
    combined["scenes"][0]["elements"][0]["reactive"] = json!({"property":"scale_y","amount":0.5});
    let combined_path = root.join("combined.json");
    let combined_out = root.join("combined-timeline.json");
    fs::write(&combined_path, serde_json::to_vec(&combined).unwrap()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(["motion", "compile-timeline"])
        .arg(&combined_path)
        .arg("--output")
        .arg(&combined_out)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let combined_manifest: Value =
        serde_json::from_slice(&fs::read(&combined_out).unwrap()).unwrap();
    let combined_scene: Value = serde_json::from_slice(
        &fs::read(root.join(combined_manifest["scenes"][0]["scene"].as_str().unwrap())).unwrap(),
    )
    .unwrap();
    let root_track = combined_scene["layers"][0]["animations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["property"] == "scale_y")
        .unwrap();
    let expected = 1.0 + 0.5 * (6 * 1300) as f64 / 32768.0;
    assert!((root_track["keyframes"][6]["value"].as_f64().unwrap() - expected).abs() < 1e-10);
    let combined_component = definition(
        &combined_scene,
        combined_scene["layers"][0]["content"]["composition"]
            .as_str()
            .unwrap(),
    );
    assert!(
        combined_component["layers"][0]["animations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["property"] == "scale_x")
    );
    let scenes: Vec<Value> = manifest["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            serde_json::from_slice(&fs::read(root.join(s["scene"].as_str().unwrap())).unwrap())
                .unwrap()
        })
        .collect();
    let early = definition(
        &scenes[0],
        scenes[0]["layers"][0]["content"]["composition"]
            .as_str()
            .unwrap(),
    );
    let late = definition(
        &scenes[0],
        scenes[0]["layers"][1]["content"]["composition"]
            .as_str()
            .unwrap(),
    );
    let outer = definition(
        &scenes[1],
        scenes[1]["layers"][0]["content"]["composition"]
            .as_str()
            .unwrap(),
    );
    let nested = definition(
        &scenes[1],
        outer["layers"][0]["content"]["composition"]
            .as_str()
            .unwrap(),
    );
    assert_ne!(early["id"], late["id"]);
    for (component, global) in [(early, 4_u64), (late, 6), (nested, 13)] {
        let keys = component["layers"][0]["animations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["property"] == "scale_x")
            .unwrap()["keyframes"]
            .as_array()
            .unwrap();
        let expected = 1.0 + 0.5 * (global * 1300) as f64 / 32768.0;
        assert!(
            (keys[4]["value"].as_f64().unwrap() - expected).abs() < 1e-10,
            "{}",
            component["id"]
        );
    }
    let parsed = rve_scene::parse_scene_bytes(&serde_json::to_vec(&scenes[0]).unwrap()).unwrap();
    let late_id = late["id"].as_str().unwrap();
    let late_comp = parsed
        .compositions
        .iter()
        .find(|component| component.id == late_id)
        .unwrap();
    let sample = rve_scene::FrameSample::new(9, 1, 2).unwrap();
    let expected = 1.0 + 0.5 * (11 * 1300) as f64 / 32768.0;
    // At global 11.5, the final reachable RMS value must be held through the scene boundary.
    assert!(
        (late_comp.layers[0]
            .evaluated_transform_sample(sample)
            .scale_x
            - expected)
            .abs()
            < 1e-10
    );
    let cpu = root.join("cpu.png");
    let preview = |output: &Path, backend: &str| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&timeline)
            .args(["--frame", "6", "--backend", backend, "--output"])
            .arg(output)
            .output()
            .unwrap()
    };
    let result = preview(&cpu, "cpu");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let cpu = rve_graphics::rasterize_png(&fs::read(&cpu).unwrap(), &Default::default()).unwrap();
    assert!(cpu.rgba[(3 * 64 + 3) * 4] > 200 && cpu.rgba[(3 * 64 + 33) * 4] > 200);
    // Both instances see the same global audio despite different local playback clocks.
    for y in 2..26 {
        for x in 0..24 {
            let left = (y * 64 + x + 2) * 4;
            let right = (y * 64 + x + 32) * 4;
            assert_eq!(
                &cpu.rgba[left..left + 4],
                &cpu.rgba[right..right + 4],
                "frame 6 at {x},{y}"
            );
        }
    }
    let nested_preview = root.join("nested-preview.png");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-timeline-preview")
        .arg(&timeline)
        .args(["--frame", "12", "--backend", "cpu", "--output"])
        .arg(&nested_preview)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let nested_frame =
        rve_graphics::rasterize_png(&fs::read(nested_preview).unwrap(), &Default::default())
            .unwrap();
    assert!(
        nested_frame.rgba[(3 * 64 + 3) * 4] > 200 && nested_frame.rgba[(3 * 64 + 33) * 4] > 200
    );
    // The nested playback-offset instance must agree with a direct instance at the same global frame.
    for y in 2..26 {
        for x in 0..24 {
            let left = (y * 64 + x + 2) * 4;
            let right = (y * 64 + x + 32) * 4;
            assert_eq!(
                &nested_frame.rgba[left..left + 4],
                &nested_frame.rgba[right..right + 4],
                "frame 12 at {x},{y}"
            );
        }
    }
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        let path = root.join("gpu.png");
        let result = preview(&path, "gpu");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let gpu =
            rve_graphics::rasterize_png(&fs::read(path).unwrap(), &Default::default()).unwrap();
        assert!(
            cpu.rgba
                .iter()
                .zip(gpu.rgba.iter())
                .all(|(a, b)| a.abs_diff(*b) <= 3)
        );
        let path = root.join("nested-gpu.png");
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-timeline-preview")
            .arg(&timeline)
            .args(["--frame", "12", "--backend", "gpu", "--output"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let gpu_nested =
            rve_graphics::rasterize_png(&fs::read(path).unwrap(), &Default::default()).unwrap();
        assert!(
            nested_frame
                .rgba
                .iter()
                .zip(gpu_nested.rgba.iter())
                .all(|(a, b)| a.abs_diff(*b) <= 3)
        );
        "gpu"
    } else {
        "cpu"
    };
    if std::env::var_os("RVE_VERIFY_COMPONENT_REACTIVE").is_none() {
        return;
    }
    let output = root.join("output.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&timeline)
        .args(["--backend", backend, "--output"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_output = rve_media_oracle::Media::read(&output).unwrap();
    let decoded = verified_output.samples;
    let samples = decoded;
    assert_eq!(samples.len() as u64, tick(20));
    for (n, actual) in samples.iter().enumerate() {
        let frame = (0..20)
            .find(|f| n as u64 >= tick(*f) && (n as u64) < tick(*f + 1))
            .unwrap();
        let expected = ((frame * 1300) as f64 * 32767.0 / 32768.0).round() as i16;
        assert!(
            actual.abs_diff(expected) <= 1,
            "sample {n}: {actual} vs {expected}"
        );
    }
    let video = verified_output.rgb;
    assert_eq!(video.len(), 64 * 32 * 3 * 20);
    let probe = verified_output.pts.clone();
    let times = probe;
    assert_eq!(times.len(), 20);
    for (index, time) in times.iter().enumerate() {
        assert!((time - index as f64 * 1001.0 / 30000.0).abs() < 0.000001);
    }
}
