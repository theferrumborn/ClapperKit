//! GPU/CPU parity for a Scene24 video-clip layer using retained decoded snapshots.
#![cfg(feature = "gpu")]

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;

use rve_render::{Backend, ClipFrameProvider, ClipFrameSnapshot, Renderer, RendererInputs};
use rve_scene::{Scene, parse_scene_bytes};
use serde_json::json;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;
const TIMESCALE: u32 = 30_000;

struct FixtureProvider {
    frames: Vec<ClipFrameSnapshot>,
    identity: blake3::Hash,
    resident_bytes: u64,
}

impl FixtureProvider {
    fn new() -> Self {
        let scale = NonZeroU32::new(TIMESCALE).unwrap();
        let frame = |pts: i64, bytes: &'static [u8]| {
            ClipFrameSnapshot::new(
                WIDTH,
                HEIGHT,
                pts,
                scale,
                Arc::from(bytes),
                WIDTH as u64 * HEIGHT as u64 * 4,
            )
            .unwrap()
        };
        let frames = vec![
            frame(
                0,
                include_bytes!("fixtures/clip-av1-reference/frame-0.rgba"),
            ),
            frame(
                37 * 1001,
                include_bytes!("fixtures/clip-av1-reference/frame-37.rgba"),
            ),
            frame(
                149 * 1001,
                include_bytes!("fixtures/clip-av1-reference/frame-149.rgba"),
            ),
        ];
        let mut hash = blake3::Hasher::new();
        hash.update(b"render-scene24-clip-provider-v1");
        for frame in &frames {
            hash.update(frame.identity().as_bytes());
        }
        Self {
            resident_bytes: frames.len() as u64
                * (WIDTH as u64 * HEIGHT as u64 * 4
                    + std::mem::size_of::<ClipFrameSnapshot>() as u64),
            identity: hash.finalize(),
            frames,
        }
    }
}

impl ClipFrameProvider for FixtureProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }

    fn resident_bytes(&self) -> u64 {
        self.resident_bytes
    }

    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String> {
        let requested = i128::from(pts) * i128::from(timescale.get());
        Ok(self
            .frames
            .iter()
            .find(|frame| {
                i128::from(frame.pts()) * i128::from(frame.timescale().get()) == requested
            })
            .cloned())
    }
}

fn scene() -> Scene {
    let document = json!({
        "schema_version": 24,
        "name": "clip-gpu-parity",
        "width": WIDTH,
        "height": HEIGHT,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 90,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": WIDTH,
                "height": HEIGHT,
                "source_fps": {"numerator": 30000, "denominator": 1001},
                "source_start_frame": 0,
                "source_frames": 150
            },
            "color": [1.0, 1.0, 1.0, 1.0]
        }]
    });
    parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap()
}

fn inputs(provider: Arc<dyn ClipFrameProvider>) -> RendererInputs {
    let mut inputs = RendererInputs::default();
    // The provider owns decoded pixels; a placeholder keeps the declared asset
    // identity checks meaningful without reopening a source path.
    inputs
        .asset_bytes
        .insert("clip".into(), Arc::from(vec![0_u8; 1]));
    let mut providers: BTreeMap<String, Arc<dyn ClipFrameProvider>> = BTreeMap::new();
    providers.insert("clip".into(), provider);
    inputs.clip_providers = providers;
    inputs
}

fn max_channel_difference(left: &[u8], right: &[u8]) -> u8 {
    assert_eq!(left.len(), right.len());
    left.iter()
        .zip(right)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

#[test]
fn gpu_clip_render_matches_cpu_and_retained_snapshot() {
    let scene = scene();
    let provider = Arc::new(FixtureProvider::new());
    let expected = include_bytes!("fixtures/clip-av1-reference/frame-37.rgba");

    let mut cpu =
        Renderer::new_with_inputs(&scene, inputs(provider.clone()), Backend::Cpu).unwrap();
    let cpu_frame = cpu.render(&scene, 38).unwrap();
    assert_eq!((cpu_frame.width, cpu_frame.height), (WIDTH, HEIGHT));
    // CPU reference maps scene frame 38 -> source frame 37.
    assert_eq!(max_channel_difference(&cpu_frame.rgba, expected), 0);

    let storage = inputs(provider);
    let mut gpu = match Renderer::new_with_inputs(&scene, storage, Backend::Gpu) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("SKIP: GPU adapter unavailable: {error}");
            return;
        }
    };
    let gpu_frame = gpu.render(&scene, 38).unwrap();
    assert_eq!((gpu_frame.width, gpu_frame.height), (WIDTH, HEIGHT));
    let cpu_vs_gpu = max_channel_difference(&cpu_frame.rgba, &gpu_frame.rgba);
    let gpu_vs_reference = max_channel_difference(&gpu_frame.rgba, expected);
    eprintln!(
        "clip GPU parity: cpu-vs-gpu max channel diff {cpu_vs_gpu}, gpu-vs-reference {gpu_vs_reference}"
    );
    assert!(
        cpu_vs_gpu <= 1,
        "GPU clip differs from CPU reference by {cpu_vs_gpu} channel values"
    );
    assert!(
        gpu_vs_reference <= 1,
        "GPU clip differs from retained snapshot by {gpu_vs_reference} channel values"
    );
}

fn dual_scene() -> Scene {
    let document = json!({
        "schema_version": 24,
        "name": "clip-gpu-dual-parity",
        "width": WIDTH,
        "height": HEIGHT,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 90,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [
            {"id": "clip", "path": "clips/a.mp4", "kind": "clip"},
            {"id": "clip2", "path": "clips/a.mp4", "kind": "clip"}
        ],
        "layers": [
            {
                "id": "base",
                "content": {
                    "type": "video_clip",
                    "asset": "clip",
                    "width": WIDTH,
                    "height": HEIGHT,
                    "source_fps": {"numerator": 30000, "denominator": 1001},
                    "source_start_frame": 0,
                    "source_frames": 150
                },
                "color": [1.0, 1.0, 1.0, 1.0]
            },
            {
                "id": "inset",
                "content": {
                    "type": "video_clip",
                    "asset": "clip2",
                    "width": 160,
                    "height": 90,
                    "source_fps": {"numerator": 30000, "denominator": 1001},
                    "source_start_frame": 0,
                    "source_frames": 150
                },
                "transform": {"x": 40.0, "y": 20.0, "opacity": 0.7},
                "color": [1.0, 1.0, 1.0, 1.0]
            }
        ]
    });
    parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap()
}

fn dual_inputs(provider: Arc<FixtureProvider>) -> RendererInputs {
    let mut inputs = inputs(provider.clone());
    inputs
        .asset_bytes
        .insert("clip2".into(), Arc::from(vec![0_u8; 1]));
    inputs.clip_providers.insert("clip2".into(), provider);
    inputs
}

#[test]
fn gpu_two_clip_layers_match_cpu() {
    let scene = dual_scene();
    let provider = Arc::new(FixtureProvider::new());
    let mut cpu =
        Renderer::new_with_inputs(&scene, dual_inputs(provider.clone()), Backend::Cpu).unwrap();
    let cpu_frame = cpu.render(&scene, 38).unwrap();
    assert_eq!((cpu_frame.width, cpu_frame.height), (WIDTH, HEIGHT));

    let mut gpu = match Renderer::new_with_inputs(&scene, dual_inputs(provider), Backend::Gpu) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("SKIP: GPU adapter unavailable: {error}");
            return;
        }
    };
    let gpu_frame = gpu.render(&scene, 38).unwrap();
    assert_eq!((gpu_frame.width, gpu_frame.height), (WIDTH, HEIGHT));
    let diff = max_channel_difference(&cpu_frame.rgba, &gpu_frame.rgba);
    eprintln!("dual clip GPU parity: cpu-vs-gpu max channel diff {diff}");
    assert!(
        diff <= 1,
        "two clip layers differ between CPU and GPU by {diff} channel values"
    );
}

struct SyntheticProvider {
    frames: Vec<ClipFrameSnapshot>,
    identity: blake3::Hash,
    resident_bytes: u64,
}

impl SyntheticProvider {
    fn new() -> Self {
        let scale = NonZeroU32::new(TIMESCALE).unwrap();
        let mut frames = Vec::new();
        for frame_index in 0..6_u32 {
            let mut rgba = vec![0_u8; (WIDTH * HEIGHT * 4) as usize];
            for pixel in 0..(WIDTH * HEIGHT) as usize {
                let x = (pixel as u32) % WIDTH;
                let y = (pixel as u32) / WIDTH;
                let base = pixel * 4;
                rgba[base] = (x.wrapping_add(frame_index * 29) % 256) as u8;
                rgba[base + 1] = (y.wrapping_add(frame_index * 47) % 256) as u8;
                rgba[base + 2] = (x ^ y ^ (frame_index * 61)) as u8;
                rgba[base + 3] = 255;
            }
            frames.push(
                ClipFrameSnapshot::new(
                    WIDTH,
                    HEIGHT,
                    i64::from(frame_index) * 1001,
                    scale,
                    Arc::from(rgba),
                    WIDTH as u64 * HEIGHT as u64 * 4,
                )
                .unwrap(),
            );
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"render-scene24-clip-synthetic-provider-v1");
        for frame in &frames {
            hash.update(frame.identity().as_bytes());
        }
        Self {
            resident_bytes: frames.len() as u64
                * (WIDTH as u64 * HEIGHT as u64 * 4
                    + std::mem::size_of::<ClipFrameSnapshot>() as u64),
            identity: hash.finalize(),
            frames,
        }
    }
}

impl ClipFrameProvider for SyntheticProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }

    fn resident_bytes(&self) -> u64 {
        self.resident_bytes
    }

    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String> {
        let requested = i128::from(pts) * i128::from(timescale.get());
        Ok(self
            .frames
            .iter()
            .find(|frame| {
                i128::from(frame.pts()) * i128::from(frame.timescale().get()) == requested
            })
            .cloned())
    }
}

fn rotated_masked_scene() -> Scene {
    let document = json!({
        "schema_version": 24,
        "name": "clip-gpu-rotated-mask",
        "width": WIDTH,
        "height": HEIGHT,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 90,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": WIDTH,
                "height": HEIGHT,
                "source_fps": {"numerator": 30000, "denominator": 1001},
                "source_start_frame": 0,
                "source_frames": 150
            },
            "color": [1.0, 1.0, 1.0, 1.0],
            "transform": {"rotation_degrees": 18.0},
            "mask": {
                "content": {"type": "rect", "width": 210.0, "height": 120.0, "radius": 12.0},
                "transform": {"x": 10.0, "y": -6.0},
                "invert": false
            }
        }]
    });
    parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap()
}

fn animated_scene() -> Scene {
    let document = json!({
        "schema_version": 24,
        "name": "clip-gpu-animation",
        "width": WIDTH,
        "height": HEIGHT,
        "fps": {"numerator": 30000, "denominator": 1001},
        "duration_frames": 6,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": WIDTH,
                "height": HEIGHT,
                "source_fps": {"numerator": 30000, "denominator": 1001},
                "source_start_frame": 0,
                "source_frames": 150
            },
            "color": [1.0, 1.0, 1.0, 1.0]
        }]
    });
    parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap()
}

#[test]
fn gpu_rotated_masked_clip_matches_cpu() {
    let scene = rotated_masked_scene();
    let provider = Arc::new(FixtureProvider::new());
    let mut cpu =
        Renderer::new_with_inputs(&scene, inputs(provider.clone()), Backend::Cpu).unwrap();
    let cpu_frame = cpu.render(&scene, 38).unwrap();
    let mut gpu = match Renderer::new_with_inputs(&scene, inputs(provider), Backend::Gpu) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("SKIP: GPU adapter unavailable: {error}");
            return;
        }
    };
    let gpu_frame = gpu.render(&scene, 38).unwrap();
    let diff = max_channel_difference(&cpu_frame.rgba, &gpu_frame.rgba);
    eprintln!("rotated/masked clip GPU parity: cpu-vs-gpu max channel diff {diff}");
    assert!(
        diff <= 1,
        "rotated/masked clip differs between CPU and GPU by {diff} channel values"
    );
}

#[test]
fn gpu_clip_snapshot_changes_match_cpu_across_frames() {
    let scene = animated_scene();
    let provider = Arc::new(SyntheticProvider::new());
    let mut cpu =
        Renderer::new_with_inputs(&scene, inputs(provider.clone()), Backend::Cpu).unwrap();
    let mut gpu = match Renderer::new_with_inputs(&scene, inputs(provider), Backend::Gpu) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("SKIP: GPU adapter unavailable: {error}");
            return;
        }
    };
    let mut previous: Option<Vec<u8>> = None;
    for frame_index in 0..3_u64 {
        let cpu_frame = cpu.render(&scene, frame_index).unwrap();
        let gpu_frame = gpu.render(&scene, frame_index).unwrap();
        let diff = max_channel_difference(&cpu_frame.rgba, &gpu_frame.rgba);
        eprintln!("animated clip frame {frame_index}: cpu-vs-gpu max channel diff {diff}");
        assert!(
            diff <= 1,
            "animated clip frame {frame_index} differs between CPU and GPU by {diff}"
        );
        if let Some(previous) = &previous {
            assert_ne!(
                previous, &cpu_frame.rgba,
                "clip animation must change pixels across frames"
            );
        }
        previous = Some(cpu_frame.rgba);
    }
}

fn inverted_mask_scene() -> Scene {
    let document = json!({
        "schema_version": 24,
        "name": "clip-gpu-inverted-mask",
        "width": WIDTH,
        "height": HEIGHT,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 90,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": WIDTH,
                "height": HEIGHT,
                "source_fps": {"numerator": 30000, "denominator": 1001},
                "source_start_frame": 0,
                "source_frames": 150
            },
            "color": [1.0, 1.0, 1.0, 1.0],
            "mask": {
                "content": {"type": "circle", "radius": 52.0},
                "transform": {"x": 24.0, "y": 12.0},
                "invert": true
            }
        }]
    });
    parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap()
}

#[test]
fn gpu_inverted_mask_clip_matches_cpu() {
    let scene = inverted_mask_scene();
    let provider = Arc::new(FixtureProvider::new());
    let mut cpu =
        Renderer::new_with_inputs(&scene, inputs(provider.clone()), Backend::Cpu).unwrap();
    let cpu_frame = cpu.render(&scene, 38).unwrap();
    let mut gpu = match Renderer::new_with_inputs(&scene, inputs(provider), Backend::Gpu) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("SKIP: GPU adapter unavailable: {error}");
            return;
        }
    };
    let gpu_frame = gpu.render(&scene, 38).unwrap();
    let diff = max_channel_difference(&cpu_frame.rgba, &gpu_frame.rgba);
    eprintln!("inverted-mask clip GPU parity: cpu-vs-gpu max channel diff {diff}");
    assert!(
        diff <= 1,
        "inverted-mask clip differs between CPU and GPU by {diff} channel values"
    );
}
fn rotate_ccw_rgba(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let out_width = height;
    let out_height = width;
    let mut out = vec![0u8; rgba.len()];
    for out_y in 0..out_height {
        for out_x in 0..out_width {
            let src_x = width - 1 - out_y;
            let src_y = out_x;
            let src = (src_y * width + src_x) * 4;
            let dst = (out_y * out_width + out_x) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    out
}

struct RotatedFixtureProvider {
    frames: Vec<ClipFrameSnapshot>,
    identity: blake3::Hash,
    resident_bytes: u64,
}

impl RotatedFixtureProvider {
    fn new() -> Self {
        let scale = NonZeroU32::new(TIMESCALE).unwrap();
        let mut frames = Vec::new();
        for (pts, source) in [
            (
                0_i64,
                include_bytes!("fixtures/clip-av1-reference/frame-0.rgba").as_slice(),
            ),
            (
                37 * 1001,
                include_bytes!("fixtures/clip-av1-reference/frame-37.rgba").as_slice(),
            ),
            (
                149 * 1001,
                include_bytes!("fixtures/clip-av1-reference/frame-149.rgba").as_slice(),
            ),
        ] {
            let rgba = rotate_ccw_rgba(source, WIDTH as usize, HEIGHT as usize);
            frames.push(
                ClipFrameSnapshot::new(
                    HEIGHT,
                    WIDTH,
                    pts,
                    scale,
                    Arc::from(rgba),
                    HEIGHT as u64 * WIDTH as u64 * 4,
                )
                .unwrap(),
            );
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"render-scene24-rotated-clip-provider-v1");
        for frame in &frames {
            hash.update(frame.identity().as_bytes());
        }
        Self {
            resident_bytes: frames.len() as u64
                * (WIDTH as u64 * HEIGHT as u64 * 4
                    + std::mem::size_of::<ClipFrameSnapshot>() as u64),
            identity: hash.finalize(),
            frames,
        }
    }
}

impl ClipFrameProvider for RotatedFixtureProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }
    fn resident_bytes(&self) -> u64 {
        self.resident_bytes
    }
    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String> {
        let requested = i128::from(pts) * i128::from(timescale.get());
        Ok(self
            .frames
            .iter()
            .find(|frame| {
                i128::from(frame.pts()) * i128::from(frame.timescale().get()) == requested
            })
            .cloned())
    }
}

fn rotated_scene() -> Scene {
    let document = json!({
        "schema_version": 24,
        "name": "clip-gpu-rotated-source",
        "width": HEIGHT,
        "height": WIDTH,
        "fps": {"numerator": 30, "denominator": 1},
        "duration_frames": 90,
        "background": [0.0, 0.0, 0.0, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "clips/a.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": HEIGHT,
                "height": WIDTH,
                "source_fps": {"numerator": 30000, "denominator": 1001},
                "source_start_frame": 0,
                "source_frames": 150
            },
            "color": [1.0, 1.0, 1.0, 1.0]
        }]
    });
    parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap()
}

#[test]
fn gpu_rotated_source_snapshot_matches_cpu() {
    let scene = rotated_scene();
    let provider = Arc::new(RotatedFixtureProvider::new());
    let mut cpu =
        Renderer::new_with_inputs(&scene, inputs(provider.clone()), Backend::Cpu).unwrap();
    let cpu_frame = cpu.render(&scene, 38).unwrap();
    assert_eq!((cpu_frame.width, cpu_frame.height), (HEIGHT, WIDTH));
    let mut gpu = match Renderer::new_with_inputs(&scene, inputs(provider), Backend::Gpu) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("SKIP: GPU adapter unavailable: {error}");
            return;
        }
    };
    let gpu_frame = gpu.render(&scene, 38).unwrap();
    let diff = max_channel_difference(&cpu_frame.rgba, &gpu_frame.rgba);
    eprintln!("rotated-source clip GPU parity: cpu-vs-gpu max channel diff {diff}");
    assert!(
        diff <= 1,
        "rotated-source clip differs by {diff} channel values"
    );
}
fn flip_horizontal_rgba(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; rgba.len()];
    for y in 0..height {
        for x in 0..width {
            let src = (y * width + x) * 4;
            let dst = (y * width + (width - 1 - x)) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    out
}

struct MirroredFixtureProvider {
    frames: Vec<ClipFrameSnapshot>,
    identity: blake3::Hash,
    resident_bytes: u64,
}

impl MirroredFixtureProvider {
    fn new() -> Self {
        let scale = NonZeroU32::new(TIMESCALE).unwrap();
        let mut frames = Vec::new();
        for (pts, source) in [
            (
                0_i64,
                include_bytes!("fixtures/clip-av1-reference/frame-0.rgba").as_slice(),
            ),
            (
                37 * 1001,
                include_bytes!("fixtures/clip-av1-reference/frame-37.rgba").as_slice(),
            ),
            (
                149 * 1001,
                include_bytes!("fixtures/clip-av1-reference/frame-149.rgba").as_slice(),
            ),
        ] {
            let rgba = flip_horizontal_rgba(source, WIDTH as usize, HEIGHT as usize);
            frames.push(
                ClipFrameSnapshot::new(
                    WIDTH,
                    HEIGHT,
                    pts,
                    scale,
                    Arc::from(rgba),
                    WIDTH as u64 * HEIGHT as u64 * 4,
                )
                .unwrap(),
            );
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"render-scene24-mirrored-clip-provider-v1");
        for frame in &frames {
            hash.update(frame.identity().as_bytes());
        }
        Self {
            resident_bytes: frames.len() as u64
                * (WIDTH as u64 * HEIGHT as u64 * 4
                    + std::mem::size_of::<ClipFrameSnapshot>() as u64),
            identity: hash.finalize(),
            frames,
        }
    }
}

impl ClipFrameProvider for MirroredFixtureProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }
    fn resident_bytes(&self) -> u64 {
        self.resident_bytes
    }
    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String> {
        let requested = i128::from(pts) * i128::from(timescale.get());
        Ok(self
            .frames
            .iter()
            .find(|frame| {
                i128::from(frame.pts()) * i128::from(frame.timescale().get()) == requested
            })
            .cloned())
    }
}

#[test]
fn gpu_mirrored_source_snapshot_matches_cpu() {
    let scene = scene();
    let provider = Arc::new(MirroredFixtureProvider::new());
    let mut cpu =
        Renderer::new_with_inputs(&scene, inputs(provider.clone()), Backend::Cpu).unwrap();
    let cpu_frame = cpu.render(&scene, 38).unwrap();
    let mut gpu = match Renderer::new_with_inputs(&scene, inputs(provider), Backend::Gpu) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("SKIP: GPU adapter unavailable: {error}");
            return;
        }
    };
    let gpu_frame = gpu.render(&scene, 38).unwrap();
    let diff = max_channel_difference(&cpu_frame.rgba, &gpu_frame.rgba);
    eprintln!("mirrored-source clip GPU parity: cpu-vs-gpu max channel diff {diff}");
    assert!(
        diff <= 1,
        "mirrored-source clip differs by {diff} channel values"
    );
}
