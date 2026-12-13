//! Scene-derived cue metadata reaches caption authoring without manual JSON copying.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn run(args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(if success {
        &output.stdout
    } else {
        &output.stderr
    })
    .unwrap()
}

struct Fixture {
    root: PathBuf,
    request: PathBuf,
    source: PathBuf,
    output: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

fn fixture(label: &str) -> Fixture {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("cli-caption-scene-{label}-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let request = root.join("request.json");
    let source = root.join("source.json");
    let output = root.join("bound.json");
    fs::write(
        root.join("layout.json"),
        include_bytes!("../../../examples/caption-sequence/windows.layout.json"),
    )
    .unwrap();
    fs::write(
        root.join("bindings.json"),
        include_bytes!("../../../examples/caption-sequence/windows.cues.json"),
    )
    .unwrap();
    let mut request_value: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.audio-cues.request.json"
    ))
    .unwrap();
    let cues = request_value["audio"]["word_cues"].clone();
    let audio = json!({"sample_rate":48000,"channels":2,
        "assets":[{"id":"pcm","path":"source.wav"}],
        "tracks":[{"id":"voice","asset":"pcm","start_frame":0,"end_frame":120,
            "source_start_sample":0,"source_end_sample":192192,"loop":false,
            "channel_map":[[1.0],[1.0]]}],"word_cues":[]});
    // A bounded original silent PCM source exercises real project audio admission.
    let data_bytes = 192192_u32 * 2;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&48000_u32.to_le_bytes());
    wav.extend_from_slice(&96000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(44 + data_bytes as usize, 0);
    fs::write(root.join("source.wav"), wav).unwrap();
    let base = root.join("base.json");
    write_json(
        &base,
        &json!({"schema_version":8,"name":"Root audio cue source",
        "width":640,"height":360,"fps":{"numerator":30000,"denominator":1001},
        "duration_frames":120,"background":[0,0,0,1],"fonts":[],"layers":[],"audio":audio}),
    );
    let script = root.join("source-cues.json");
    write_json(&script, &json!({"version":1,"track":"voice","cues":cues}));
    // The bridge consumes an actual apply-track-cues output, rather than fabricated mapped cues.
    run(
        &[
            "apply-track-cues",
            base.to_str().unwrap(),
            "--script",
            script.to_str().unwrap(),
            "--output",
            source.to_str().unwrap(),
        ],
        true,
    );
    let mapped: Value = serde_json::from_slice(&fs::read(&source).unwrap()).unwrap();
    request_value["audio"] = mapped["audio"].clone();
    request_value["audio"]["word_cues"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    write_json(&request, &request_value);
    Fixture {
        root,
        request,
        source,
        output,
    }
}

fn bind(f: &Fixture, source: &Path, request: &Path, success: bool) -> Value {
    run(
        &[
            "styles",
            "caption-cues",
            f.root.join("layout.json").to_str().unwrap(),
            request.to_str().unwrap(),
            "--cues",
            f.root.join("bindings.json").to_str().unwrap(),
            "--audio-scene",
            source.to_str().unwrap(),
            "--output",
            f.output.to_str().unwrap(),
        ],
        success,
    )
}

fn rejects_without_publication(f: &Fixture, source: &Path, request: &Path) {
    let before_source = fs::read(source).unwrap();
    let before_request = fs::read(request).unwrap();
    bind(f, source, request, false);
    assert!(!f.output.exists());
    assert_eq!(fs::read(source).unwrap(), before_source);
    assert_eq!(fs::read(request).unwrap(), before_request);
}

#[test]
fn mapped_scene_cues_bind_captions_and_preserve_inputs_and_existing_output() {
    let f = fixture("success");
    let request_before = fs::read(&f.request).unwrap();
    let source_before = fs::read(&f.source).unwrap();
    let report = bind(&f, &f.source, &f.request, true);
    assert_eq!(report["placements"][0]["start_frame"], 1);
    assert_eq!(report["placements"][3]["end_frame"], 120);
    let output_before = fs::read(&f.output).unwrap();
    let bound = rve_project::style::parse_request(&output_before).unwrap();
    assert_eq!(bound.content.text["a"], "İlk söz");
    assert_eq!(bound.content.text["d"], "Final");
    assert_eq!(bound.timeline.events["a_in"], 1);
    assert_eq!(bound.timeline.events["d_end"], 120);
    let mapped: Value = serde_json::from_slice(&source_before).unwrap();
    assert_eq!(
        serde_json::to_value(bound.audio.unwrap()).unwrap(),
        mapped["audio"]
    );
    // Exclusive publication must leave all three files unchanged on a repeated command.
    bind(&f, &f.source, &f.request, false);
    assert_eq!(fs::read(&f.output).unwrap(), output_before);
    assert_eq!(fs::read(&f.request).unwrap(), request_before);
    assert_eq!(fs::read(&f.source).unwrap(), source_before);
}

#[test]
fn incompatible_scene_clocks_audio_and_existing_cues_publish_nothing() {
    let f = fixture("incompatible");
    let original_source: Value = serde_json::from_slice(&fs::read(&f.source).unwrap()).unwrap();
    let original_request: Value = serde_json::from_slice(&fs::read(&f.request).unwrap()).unwrap();
    let mut bad_sources = Vec::new();
    let mut fps = original_source.clone();
    fps["fps"] = json!({"numerator":24,"denominator":1});
    bad_sources.push(fps);
    let mut duration = original_source.clone();
    duration["duration_frames"] = 121.into();
    bad_sources.push(duration);
    let mut audio = original_source.clone();
    audio["audio"]["channels"] = 1.into();
    audio["audio"]["tracks"][0]["channel_map"] = json!([[1.0]]);
    bad_sources.push(audio);
    for source in bad_sources {
        write_json(&f.source, &source);
        rejects_without_publication(&f, &f.source, &f.request);
    }
    write_json(&f.source, &original_source);
    let mut changed_prefix = original_request.clone();
    changed_prefix["audio"]["word_cues"][0]["text"] = "changed existing cue".into();
    write_json(&f.request, &changed_prefix);
    rejects_without_publication(&f, &f.source, &f.request);
    // A request containing additional metadata cannot be silently shortened by a stale scene.
    let mut longer_prefix = original_request.clone();
    longer_prefix["audio"]["word_cues"] = original_source["audio"]["word_cues"].clone();
    let mut stale_source = original_source.clone();
    stale_source["audio"]["word_cues"]
        .as_array_mut()
        .unwrap()
        .truncate(3);
    write_json(&f.source, &stale_source);
    write_json(&f.request, &longer_prefix);
    rejects_without_publication(&f, &f.source, &f.request);
    write_json(&f.source, &original_source);
    write_json(&f.request, &original_request);
    let other = f.root.join("other");
    fs::create_dir(&other).unwrap();
    fs::copy(f.root.join("source.wav"), other.join("source.wav")).unwrap();
    let other_source = other.join("source.json");
    write_json(&other_source, &original_source);
    rejects_without_publication(&f, &other_source, &f.request);
    #[cfg(unix)]
    {
        // Lexically sibling symlinks must not disguise a different asset root.
        let source_link = f.root.join("source-link.json");
        std::os::unix::fs::symlink(&other_source, &source_link).unwrap();
        rejects_without_publication(&f, &source_link, &f.request);
        let other_request = other.join("request.json");
        write_json(&other_request, &original_request);
        let request_link = f.root.join("request-link.json");
        std::os::unix::fs::symlink(&other_request, &request_link).unwrap();
        rejects_without_publication(&f, &f.source, &request_link);
        // Both inputs may resolve together while the output still has a different asset root.
        rejects_without_publication(&f, &source_link, &request_link);
    }
}

#[test]
fn large_cue_bridge_publishes_a_bounded_request_that_compile_can_read() {
    let f = fixture("large-output");
    let mut source: Value = serde_json::from_slice(&fs::read(&f.source).unwrap()).unwrap();
    let mut request: Value = serde_json::from_slice(&fs::read(&f.request).unwrap()).unwrap();
    source["duration_frames"] = 180.into();
    request["timeline"]["duration_frames"] = 180.into();
    let cues = source["audio"]["word_cues"].as_array_mut().unwrap();
    // These root-clock metadata cues stay inside 288288 samples but are not caption bindings.
    for i in 0..11_000_u64 {
        cues.push(json!({"text":"x","start_sample":192192+i,"end_sample":192193+i}));
    }
    write_json(&f.source, &source);
    write_json(&f.request, &request);
    let source_before = fs::read(&f.source).unwrap();
    let request_before = fs::read(&f.request).unwrap();
    bind(&f, &f.source, &f.request, true);
    let bytes = fs::read(&f.output).unwrap();
    let limit = rve_project::style::MAX_SOURCE_BYTES;
    assert!(bytes.len() <= limit);
    let bound = rve_project::style::parse_request(&bytes).unwrap();
    assert!(serde_json::to_vec_pretty(&bound).unwrap().len() > limit);
    assert!(serde_json::to_vec(&bound).unwrap().len() <= limit);
    assert_eq!(bound.audio.as_ref().unwrap().word_cues.len(), 11_004);
    assert_eq!(bound.timeline.events["a_in"], 1);
    assert_eq!(bound.timeline.events["d_end"], 120);
    assert_eq!(fs::read(&f.source).unwrap(), source_before);
    assert_eq!(fs::read(&f.request).unwrap(), request_before);
    // Exercise the actual downstream reader and compiler, including local font/audio admission.
    let font_root = f.root.join("assets/fonts");
    fs::create_dir_all(&font_root).unwrap();
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/caption-sequence/assets/fonts/NotoSans-Regular.ttf"),
        font_root.join("NotoSans-Regular.ttf"),
    )
    .unwrap();
    let definition = f.root.join("recipe.json");
    run(
        &[
            "styles",
            "captions",
            f.root.join("layout.json").to_str().unwrap(),
            "--output",
            definition.to_str().unwrap(),
        ],
        true,
    );
    let expanded = f.root.join("expanded.json");
    run(
        &[
            "styles",
            "compile",
            definition.to_str().unwrap(),
            f.output.to_str().unwrap(),
            "--output",
            expanded.to_str().unwrap(),
        ],
        true,
    );
    let scene = rve_scene::parse_scene_bytes(&fs::read(expanded).unwrap()).unwrap();
    assert_eq!(scene.audio.unwrap().word_cues.len(), 11_004);
    assert_eq!(scene.duration_frames, 180);
}
