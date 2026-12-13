//! Structural probe for one fragmented MP4 carrying AV1 video and PCM S16LE.
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use rve_media::{
    ExportOptions, ExportTuning, FrameSource, MediaError, PcmAudio, export_mp4_with_source_and_pcm,
    export_mp4_with_source_and_pcm_pipelined_tuned,
};
use rve_render::Frame;
use rve_scene::parse_scene_bytes;

struct SolidFrames {
    width: u32,
    height: u32,
}

impl FrameSource for SolidFrames {
    fn frame(&mut self, _scene: &rve_scene::Scene, index: u64) -> Result<Frame, MediaError> {
        let mut rgba = vec![0_u8; (self.width * self.height * 4) as usize];
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[0] = 20;
            pixel[1] = ((index * 3) % 200) as u8;
            pixel[2] = 120;
            pixel[3] = 255;
        }
        Ok(Frame {
            width: self.width,
            height: self.height,
            rgba,
        })
    }
}

#[test]
fn fragmented_mp4_carries_av1_video_and_pcm_audio() {
    let scene_json = br#"{
      "schema_version": 18,
      "name": "pcm video probe",
      "width": 64,
      "height": 64,
      "fps": {"numerator": 30, "denominator": 1},
      "duration_frames": 30,
      "background": [0.0, 0.0, 0.0, 1.0],
      "fonts": [],
      "layers": [{
        "id": "box",
        "content": {"type": "rect", "width": 32.0, "height": 32.0, "radius": 0.0},
        "color": [1.0, 0.3, 0.1, 1.0],
        "transform": {"x": 16.0, "y": 16.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
        "animations": [],
        "start_frame": 0,
        "end_frame": 30
      }]
    }"#;
    let scene = parse_scene_bytes(scene_json).unwrap();
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pcm-video-probe.mp4");
    let _ = fs::remove_file(&path);
    let mut source = SolidFrames {
        width: 64,
        height: 64,
    };
    let mut samples = Vec::with_capacity(48_000 * 2);
    for frame in 0..48_000_u32 {
        let value =
            (((frame as f64 / 48_000.0) * 440.0 * std::f64::consts::TAU).sin() * 2_000.0) as i16;
        samples.push(value);
        samples.push(value);
    }
    let audio = PcmAudio {
        sample_rate: 48_000,
        channels: 2,
        samples,
    };
    let stats = export_mp4_with_source_and_pcm(
        &scene,
        &mut source,
        &audio,
        &path,
        &ExportOptions::default(),
        &ExportTuning::default(),
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert_eq!(stats.frames_encoded, 30);
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.len() > 10_000, "probe is too small: {}", bytes.len());
    assert_eq!(&bytes[4..8], b"ftyp");
}

#[test]
fn pipelined_pcm_export_matches_the_serial_bytes() {
    let scene_json = br#"{
      "schema_version": 18,
      "name": "pcm pipeline equality",
      "width": 64,
      "height": 64,
      "fps": {"numerator": 30, "denominator": 1},
      "duration_frames": 30,
      "background": [0.0, 0.0, 0.0, 1.0],
      "fonts": [],
      "layers": [{
        "id": "box",
        "content": {"type": "rect", "width": 32.0, "height": 32.0, "radius": 0.0},
        "color": [0.2, 0.6, 0.9, 1.0],
        "transform": {"x": 16.0, "y": 16.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
        "animations": [],
        "start_frame": 0,
        "end_frame": 30
      }]
    }"#;
    let scene = parse_scene_bytes(scene_json).unwrap();
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let serial_path = folder.join("pcm-serial.mp4");
    let pipeline_path = folder.join("pcm-pipeline.mp4");
    let _ = fs::remove_file(&serial_path);
    let _ = fs::remove_file(&pipeline_path);
    let mut samples = Vec::with_capacity(48_000 * 2);
    for frame in 0..48_000_u32 {
        let value =
            (((frame as f64 / 48_000.0) * 330.0 * std::f64::consts::TAU).sin() * 1_500.0) as i16;
        samples.push(value);
        samples.push(value);
    }
    let audio = PcmAudio {
        sample_rate: 48_000,
        channels: 2,
        samples,
    };
    let options = ExportOptions {
        threads: 2,
        fragment_frames: 4,
        ..ExportOptions::default()
    };
    let tuning = ExportTuning::default();
    let serial_stats = export_mp4_with_source_and_pcm(
        &scene,
        &mut SolidFrames {
            width: 64,
            height: 64,
        },
        &audio,
        &serial_path,
        &options,
        &tuning,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    let pipelined_stats = export_mp4_with_source_and_pcm_pipelined_tuned(
        &scene,
        &mut SolidFrames {
            width: 64,
            height: 64,
        },
        &audio,
        &pipeline_path,
        &options,
        &tuning,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert_eq!(serial_stats.frames_encoded, 30);
    assert_eq!(pipelined_stats.frames_encoded, 30);
    assert_eq!(
        fs::read(&serial_path).unwrap(),
        fs::read(&pipeline_path).unwrap(),
        "pipelined PCM export must reproduce the serial fragmented MP4 bytes"
    );
}
