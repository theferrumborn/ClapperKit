//! Project admission, immutable capture and native rendering of animated clip sources.
use std::{
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use rve_project::Project;
use rve_render::{Backend, Frame, Renderer, kernels::TrustedKernelRegistry};
use rve_scene::{Content, FrameRate, ResourceLimits};
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
        fs::create_dir_all(&parent).unwrap();
        loop {
            let path = parent.join(format!(
                "animated-capture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create fixture: {error}"),
            }
        }
    }

    fn write_scene(&self, scene: &Value) -> PathBuf {
        let path = self.0.join("scene.json");
        fs::write(&path, serde_json::to_vec(scene).unwrap()).unwrap();
        path
    }

    fn png_sequence(&self, name: &str, size: u32, colors: &[[u8; 4]]) {
        let mut archive = b"RVEPNG01".to_vec();
        archive.extend_from_slice(&10_u32.to_le_bytes());
        archive.extend_from_slice(&1_u32.to_le_bytes());
        archive.extend_from_slice(&(colors.len() as u32).to_le_bytes());
        for (index, color) in colors.iter().enumerate() {
            let path = self.0.join(format!("{name}-{index}.png"));
            Frame {
                width: size,
                height: size,
                rgba: color.repeat((size * size) as usize),
            }
            .save_png(&path)
            .unwrap();
            let png = fs::read(path).unwrap();
            archive.extend_from_slice(&(png.len() as u32).to_le_bytes());
            archive.extend_from_slice(&png);
        }
        fs::write(self.0.join(name), archive).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // This directory was created exclusively by this test, never reused.
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn clip(id: &str, asset: &str, size: u32, start: u64, frames: u64) -> Value {
    json!({
        "id": id, "color": [1,1,1,1],
        "content": {"type":"video_clip", "asset":asset, "width":size, "height":size,
            "source_fps":{"numerator":10,"denominator":1},
            "source_start_frame":start, "source_frames":frames}
    })
}

fn scene(size: u32) -> Value {
    json!({
        "schema_version":34, "name":"captured animation", "width":size, "height":size,
        "fps":{"numerator":10,"denominator":1}, "duration_frames":2,
        "background":[0,0,0,0], "fonts":[],
        "assets":[{"id":"a","path":"a.rvepng","kind":"clip"}],
        "layers":[clip("clip-a", "a", size, 1, 2)]
    })
}

fn open_with_limits(
    path: &Path,
    limits: &ResourceLimits,
) -> Result<Project, rve_project::ProjectError> {
    Project::open_with_limits_and_kernels(path, limits, TrustedKernelRegistry::builtin())
}

fn render_pixel(project: &Project, frame: u64) -> [u8; 4] {
    let mut renderer =
        Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let image = renderer.render(&project.scene, frame).unwrap();
    let index = ((image.height / 2 * image.width + image.width / 2) * 4) as usize;
    image.rgba[index..index + 4].try_into().unwrap()
}

#[test]
fn captured_png_sequence_is_immutable_and_new_open_changes_identity() {
    let fixture = Fixture::new();
    let colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    fixture.png_sequence("a.rvepng", 8, &colors);
    let path = fixture.write_scene(&scene(8));
    let captured = Project::open(&path).unwrap();
    let old_identity = captured
        .render_inputs
        .clip_provider("a")
        .unwrap()
        .identity();
    assert_eq!(render_pixel(&captured, 0), colors[1]);
    assert_eq!(render_pixel(&captured, 1), colors[2]);

    // Reopening observes changed bytes while the admitted project retains its source snapshot.
    let replacement = [[0, 0, 0, 255], [255, 255, 0, 255], [255, 0, 255, 255]];
    fixture.png_sequence("a.rvepng", 8, &replacement);
    assert_eq!(render_pixel(&captured, 0), colors[1]);
    let snapshot = captured
        .snapshot_with_scene(captured.scene.clone())
        .unwrap();
    assert_eq!(render_pixel(&snapshot, 1), colors[2]);
    let changed = Project::open(&path).unwrap();
    assert_ne!(captured.content_hash, changed.content_hash);
    assert_ne!(
        old_identity,
        changed.render_inputs.clip_provider("a").unwrap().identity()
    );
    assert_eq!(render_pixel(&changed, 0), replacement[1]);
}

#[test]
fn nested_trim_and_edited_source_range_are_checked_against_the_capture() {
    let fixture = Fixture::new();
    fixture.png_sequence(
        "a.rvepng",
        8,
        &[[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]],
    );
    let mut nested = scene(8);
    let child = nested["layers"][0].clone();
    nested["compositions"] = json!([{"id":"child","width":8,"height":8,"duration_frames":2,
        "background":[0,0,0,0],"layers":[child]}]);
    nested["layers"] = json!([{"id":"parent","color":[1,1,1,1],
        "content":{"type":"composition","composition":"child"}}]);
    let path = fixture.write_scene(&nested);
    let project = Project::open(&path).unwrap();
    assert_eq!(render_pixel(&project, 0), [0, 255, 0, 255]);
    assert_eq!(render_pixel(&project, 1), [0, 0, 255, 255]);

    let mut out_of_range = project.scene.clone();
    let Content::VideoClip {
        source_start_frame, ..
    } = &mut out_of_range.compositions[0].layers[0].content
    else {
        panic!("expected nested clip")
    };
    *source_start_frame = 2;
    assert!(project.snapshot_with_scene(out_of_range).is_err());
    nested["compositions"][0]["layers"][0]["content"]["source_start_frame"] = json!(2);
    fixture.write_scene(&nested);
    assert!(Project::open(&path).is_err());

    nested["compositions"][0]["layers"][0]["content"]["source_start_frame"] = json!(1);
    nested["compositions"][0]["layers"][0]["content"]["source_fps"]["numerator"] = json!(11);
    fixture.write_scene(&nested);
    assert!(Project::open(&path).is_err());
    let mut wrong_clock = project.scene.clone();
    let Content::VideoClip { source_fps, .. } = &mut wrong_clock.compositions[0].layers[0].content
    else {
        panic!("expected nested clip")
    };
    *source_fps = FrameRate {
        numerator: 11,
        denominator: 1,
    };
    assert!(project.snapshot_with_scene(wrong_clock).is_err());
}

#[test]
fn captures_share_raster_budget_and_lottie_obeys_working_limit() {
    let fixture = Fixture::new();
    let colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    fixture.png_sequence("a.rvepng", 64, &colors[..2]);
    fixture.png_sequence("b.rvepng", 64, &colors[..2]);
    let mut document = scene(64);
    document["layers"][0] = clip("clip-a", "a", 64, 0, 2);
    let path = fixture.write_scene(&document);
    let mut limits = ResourceLimits::default();
    let rgba_bytes = 64 * 64 * 4;
    // One output reservation includes 4 KiB slack; the other 4 KiB admits both indexes.
    limits.max_clip_frame_bytes = rgba_bytes + 8_192;

    document["assets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"b","path":"b.rvepng","kind":"clip"}));
    document["layers"]
        .as_array_mut()
        .unwrap()
        .push(clip("clip-b", "b", 64, 0, 2));
    fixture.write_scene(&document);
    let project = open_with_limits(&path, &limits).unwrap();
    let a = project.render_inputs.clip_provider("a").unwrap();
    let b = project.render_inputs.clip_provider("b").unwrap();
    let a_frames = a.frame_memory_budget().unwrap();
    let b_frames = b.frame_memory_budget().unwrap();
    let a_work = a.decoder_reference_memory_budget().unwrap();
    let b_work = b.decoder_reference_memory_budget().unwrap();
    assert!(a_frames.same_pool(&b_frames));
    assert!(a_work.same_pool(&b_work));
    let indexes = a_frames.used_bytes();
    assert!(indexes > 0 && indexes <= 4_096);
    assert_eq!(a_work.used_bytes(), 0);

    let scale = NonZeroU32::new(10).unwrap();
    let first = a.frame_at(0, scale).unwrap().unwrap();
    assert_eq!(&first.rgba()[..4], &colors[0]);
    assert!(a_frames.used_bytes() >= indexes + rgba_bytes);
    assert!(b.frame_at(1, scale).is_err());
    assert_eq!(a_work.used_bytes(), 0);
    drop(first);
    assert_eq!(a_frames.used_bytes(), indexes);
    let second = b.frame_at(1, scale).unwrap().unwrap();
    assert_eq!(&second.rgba()[..4], &colors[1]);
    drop(second);
    assert_eq!(a_frames.used_bytes(), indexes);
    assert_eq!(a_work.used_bytes(), 0);
    drop(project);

    limits.max_clip_frame_bytes = 170_000;

    // Vector compilation and sampled rendering share the declared reference-work pool.
    let lottie = json!({"v":"5.9.0","fr":10,"ip":0,"op":2,"w":64,"h":64,"assets":[],"layers":[
        {"ty":1,"ind":1,"ip":0,"op":2,"st":0,"sw":64,"sh":64,"sc":"#0000ff",
         "ks":{"a":{"a":0,"k":[0,0]},"p":{"a":0,"k":[0,0]},"s":{"a":0,"k":[100,100]},
               "r":{"a":0,"k":0},"o":{"a":0,"k":100}}}
    ]});
    fs::write(
        fixture.0.join("v.lottie.json"),
        serde_json::to_vec(&lottie).unwrap(),
    )
    .unwrap();
    document["assets"][1] = json!({"id":"b","path":"v.lottie.json","kind":"clip"});
    fixture.write_scene(&document);
    let mut adequate = limits.clone();
    adequate.max_clip_reference_bytes = 256 * 1024 * 1024;
    let project = open_with_limits(&path, &adequate).unwrap();
    let source = project.render_inputs.clip_provider("b").unwrap();
    let pool = source.decoder_reference_memory_budget().unwrap();
    // A competing request can exhaust the shared pool after project admission.
    let held = pool.try_reserve(pool.limit_bytes()).unwrap();
    assert!(source.frame_at(0, NonZeroU32::new(10).unwrap()).is_err());
    drop(held);
    let image = source
        .frame_at(0, NonZeroU32::new(10).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(&image.rgba()[..4], &[0, 0, 255, 255]);
    let mut too_small = adequate;
    too_small.max_clip_reference_bytes = 8 * 1024 * 1024;
    assert!(open_with_limits(&path, &too_small).is_err());
}

#[test]
fn old_scene_keeps_legacy_clip_dispatch_for_new_suffix() {
    let fixture = Fixture::new();
    fixture.png_sequence("a.rvepng", 8, &[[0, 255, 0, 255], [0, 0, 255, 255]]);
    let mut old = scene(8);
    old["schema_version"] = json!(33);
    old["layers"][0] = clip("clip-a", "a", 8, 0, 2);
    let path = fixture.write_scene(&old);
    #[cfg(feature = "clip-decode")]
    {
        assert!(Project::open(&path).is_err());
        // An AV1 stream remains an AV1 source in Scene33 even with this filename suffix.
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/skill-audio-current-v1/project-sync/video.mp4");
        fs::copy(source, fixture.0.join("a.rvepng")).unwrap();
        old["layers"][0]["content"]["source_fps"] = json!({"numerator":30000,"denominator":1001});
        fixture.write_scene(&old);
        let project = Project::open(&path).unwrap();
        assert!(project.render_inputs.clip_provider("a").is_some());
        let mut upgraded = project.scene.clone();
        upgraded.schema_version = 34;
        assert!(project.snapshot_with_scene(upgraded).is_err());
    }
    #[cfg(not(feature = "clip-decode"))]
    {
        let project = Project::open(&path).unwrap();
        assert!(project.render_inputs.clip_provider("a").is_none());
        let mut renderer =
            Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), Backend::Cpu)
                .unwrap();
        assert!(renderer.render(&project.scene, 0).is_err());
        // Changing the schema would dispatch the same captured bytes to another decoder.
        let mut upgraded = project.scene.clone();
        upgraded.schema_version = 34;
        assert!(project.snapshot_with_scene(upgraded).is_err());
    }
}
