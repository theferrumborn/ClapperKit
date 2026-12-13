//! End-to-end clip plus separate synchronized WAV export.
#![cfg(feature = "clip-decode")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn evidence_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures")
        .join(relative)
}

fn scene() -> serde_json::Value {
    serde_json::json!({
        "schema_version": 24,
        "name": "clip-wav-export",
        "width": 320,
        "height": 180,
        "fps": {"numerator": 30000, "denominator": 1001},
        "duration_frames": 12,
        "background": [0.02, 0.03, 0.05, 1.0],
        "fonts": [],
        "assets": [{"id": "clip", "path": "assets/clip.mp4", "kind": "clip"}],
        "layers": [{
            "id": "video",
            "content": {
                "type": "video_clip",
                "asset": "clip",
                "width": 320.0,
                "height": 180.0,
                "source_fps": {"numerator": 30000, "denominator": 1001},
                "source_start_frame": 0,
                "source_frames": 12
            },
            "color": [1.0, 1.0, 1.0, 1.0]
        }],
        "audio": {
            "sample_rate": 44100,
            "channels": 2,
            "assets": [{"id": "clicks", "path": "assets/clicks.wav"}],
            "tracks": [{
                "id": "click-track",
                "asset": "clicks",
                "start_frame": 0,
                "end_frame": 12,
                "source_start_sample": 0,
                "source_end_sample": 17657,
                "gain": 1.0,
                "fade_in_samples": 0,
                "fade_out_samples": 0,
                "loop": false,
                "channel_map": [[1.0, 0.0], [0.0, 1.0]]
            }],
            "word_cues": []
        }
    })
}

fn pcm_frames(path: &Path) -> u64 {
    let bytes = fs::read(path).unwrap();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    let mut offset = 12;
    let mut channels = 0_u16;
    let mut sample_rate = 0_u32;
    let mut bits = 0_u16;
    let mut data_bytes = 0_u32;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let body = &bytes[offset + 8..offset + 8 + size];
        match id {
            b"fmt " => {
                channels = u16::from_le_bytes(body[2..4].try_into().unwrap());
                sample_rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                bits = u16::from_le_bytes(body[14..16].try_into().unwrap());
            }
            b"data" => data_bytes = size as u32,
            _ => {}
        }
        offset += 8 + size + (size & 1);
    }
    assert_eq!((channels, sample_rate, bits), (2, 44100, 16));
    u64::from(data_bytes) / 4
}

#[test]
fn clip_project_exports_video_and_synchronized_wav_clock() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "clip-wav-export-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::copy(
        evidence_path("skill-audio-current-v1/project-sync/video.mp4"),
        root.join("assets/clip.mp4"),
    )
    .unwrap();
    fs::copy(
        evidence_path("skill-audio-current-v1/project-sync/assets/clicks.wav"),
        root.join("assets/clicks.wav"),
    )
    .unwrap();
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&scene()).unwrap(),
    )
    .unwrap();
    let video = root.join("video.mp4");
    let audio = root.join("audio.wav");
    let manifest = root.join("sync.json");
    let output = Command::new(env!("CARGO_BIN_EXE_rve"))
        .current_dir(&root)
        .arg("render")
        .arg("scene.json")
        .arg("--output")
        .arg(&video)
        .arg("--audio-output")
        .arg(&audio)
        .arg("--sync-manifest")
        .arg(&manifest)
        .arg("--backend")
        .arg("cpu")
        .arg("--no-frame-cache")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "clip/WAV export failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(video.metadata().unwrap().len() > 0);
    assert_eq!(pcm_frames(&audio), 17_657);
    let sync: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(sync["format"], "rve-sync-v1");
    assert_eq!(sync["video"]["frames"], 12);
    assert_eq!(sync["video"]["fps"]["numerator"], 30000);
    assert_eq!(sync["video"]["fps"]["denominator"], 1001);
    assert_eq!(sync["audio"]["sample_rate"], 44100);
    assert_eq!(sync["audio"]["channels"], 2);
    assert_eq!(sync["audio"]["sample_frames"], 17_657);
    assert_eq!(sync["audio"]["terminal_error_less_than_one_sample"], true);
    fs::remove_dir_all(root).unwrap();
}
