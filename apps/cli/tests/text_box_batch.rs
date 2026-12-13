//! Batch fitting publishes one scene only after every root/definition edit succeeds.
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

fn run(args: &[&str], success: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(if success {
        &result.stdout
    } else {
        &result.stderr
    })
    .unwrap()
}

#[test]
fn batch_fits_both_owner_kinds_and_never_publishes_partial_or_existing_output() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-text-batch-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let source = json!({"schema_version":20,"name":"Batch","width":200,"height":140,"fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],"layers":[
        {"id":"title","color":[1,1,1,1],"content":{"type":"text","text":"Many words for the first title","font":"body","size":48,"max_width":190}},
        {"id":"instance","content":{"type":"composition","composition":"card"},"color":[1,1,1,1]}],
        "compositions":[{"id":"card","width":100,"height":80,"duration_frames":2,"background":[0,0,0,0],"layers":[
        {"id":"detail","color":[1,1,1,1],"content":{"type":"text","text":"Second owner caption","font":"body","size":36,"max_width":90}}]}]});
    let input = root.join("scene.json");
    let output = root.join("fitted.json");
    let edits = root.join("edits.json");
    let original = serde_json::to_vec(&source).unwrap();
    fs::write(&input, &original).unwrap();
    let mut batch = json!({"version":1,"edits":[
        {"composition":null,"layer_id":"title","rectangle":[10,10,170,45],"min_size":6,"max_size":40,"steps":18,"alignment":["center","center"]},
        {"composition":"card","layer_id":"detail","rectangle":[10,8,80,60],"min_size":6,"max_size":30,"steps":13,"alignment":["start","end"]}]});
    fs::write(&edits, serde_json::to_vec(&batch).unwrap()).unwrap();
    let args = [
        "fit-text-boxes",
        input.to_str().unwrap(),
        "--edits",
        edits.to_str().unwrap(),
        "--output",
        output.to_str().unwrap(),
    ];
    let report = run(&args, true);
    assert_eq!(report["fits"].as_array().unwrap().len(), 2);
    assert_eq!(report["fits"][1]["composition"], "card");
    let fitted = fs::read(&output).unwrap();
    run(&args, false);
    assert_eq!(fs::read(&output).unwrap(), fitted);
    assert_eq!(fs::read(&input).unwrap(), original);
    fs::remove_file(&output).unwrap();
    // The first edit fits, but failure of the second leaves no partially fitted scene.
    batch["edits"][1]["layer_id"] = "missing".into();
    fs::write(&edits, serde_json::to_vec(&batch).unwrap()).unwrap();
    run(&args, false);
    assert!(!output.exists());
    assert_eq!(fs::read(&input).unwrap(), original);
    batch["version"] = 2.into();
    fs::write(&edits, serde_json::to_vec(&batch).unwrap()).unwrap();
    run(&args, false);
    assert!(!output.exists());
    // Exercise the published four-caption edit file against fresh compiler output.
    let layout: rve_project::style::CaptionSequenceLayout = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.layout.json"
    ))
    .unwrap();
    let request: rve_project::style::RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.request.json"
    ))
    .unwrap();
    let definition = rve_project::style::prepare_caption_sequence(&layout).unwrap();
    let compiled = rve_project::style::compile(&definition, &request)
        .unwrap()
        .scene;
    fs::create_dir_all(root.join("assets/fonts")).unwrap();
    fs::write(
        root.join("assets/fonts/NotoSans-Regular.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    fs::write(&input, serde_json::to_vec(&compiled).unwrap()).unwrap();
    let exact = root.join("scene.exact.json");
    run(
        &[
            "migrate",
            input.to_str().unwrap(),
            "--target-version",
            "20",
            "--output",
            exact.to_str().unwrap(),
        ],
        true,
    );
    fs::write(
        &edits,
        include_bytes!("../../../examples/caption-sequence/windows.fit.json"),
    )
    .unwrap();
    let mut caption_args = args;
    caption_args[1] = exact.to_str().unwrap();
    assert_eq!(
        run(&caption_args, true)["fits"].as_array().unwrap().len(),
        4
    );
    fs::remove_dir_all(root).unwrap();
}
