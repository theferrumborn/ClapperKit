//! Verify real two-scene transition export and independently decoded AV1 output.
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn transition_export_decodes_the_expected_scene_sequence() {
    if std::env::var_os("RVE_VERIFY_TRANSITION_VIDEO").is_none() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "transition-video-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let scene = |background| {
        json!({"schema_version":9,"name":"transition video","width":32,"height":24,
        "fps":{"numerator":30,"denominator":1},"duration_frames":6,"seed":1,
        "background":background,"fonts":[],"layers":[{"id":"detail",
        "content":{"type":"rect","width":8,"height":8},"transform":{"x":10,"y":8},"color":[1,1,1,1]}]})
    };
    fs::write(
        root.join("from.json"),
        serde_json::to_vec(&scene([1.0, 0.0, 0.0, 1.0])).unwrap(),
    )
    .unwrap();
    fs::write(
        root.join("to.json"),
        serde_json::to_vec(&scene([0.0, 0.0, 1.0, 1.0])).unwrap(),
    )
    .unwrap();
    let timeline = root.join("timeline.json");
    fs::write(
        &timeline,
        serde_json::to_vec(&json!({"version":1,
        "from":{"scene":"from.json","start_frame":0,"duration_frames":6},
        "to":{"scene":"to.json","start_frame":0,"duration_frames":6},"transition_frames":4}))
        .unwrap(),
    )
    .unwrap();
    let video = root.join("output.mp4");
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        "gpu"
    } else {
        "cpu"
    };
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&timeline)
        .args([
            "--output",
            video.to_str().unwrap(),
            "--backend",
            backend,
            "--quantizer",
            "20",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_video = rve_media_oracle::Media::read(&video).unwrap();
    assert_eq!(verified_video.codec, "av1");
    assert_eq!((verified_video.width, verified_video.height), (32, 24));
    assert_eq!(verified_video.pts.len(), 8);
    assert!(((verified_video.pts[1] - verified_video.pts[0]) * 30. - 1.).abs() < 1e-6);

    let timestamps = verified_video.pts.clone();
    let times = timestamps;
    assert_eq!(times.len(), 8);
    for (index, time) in times.iter().enumerate() {
        assert!(
            (time - index as f64 / 30.0).abs() < 0.000_001,
            "frame {index} timestamp {time}"
        );
    }
    let decoded = verified_video.rgb;
    let stride = 32 * 24 * 3;
    assert_eq!(decoded.len(), stride * 8);
    let sample = |frame: usize| &decoded[frame * stride..frame * stride + 3];
    // Endpoints are red/blue and the flash midpoint approaches white after AV1 decoding.
    let red = sample(0);
    assert!(red[0] > 220 && red[1] < 35 && red[2] < 35, "{red:?}");
    let white = sample(4);
    assert!(white.iter().all(|v| *v > 220), "{white:?}");
    let blue = sample(7);
    assert!(blue[2] > 220 && blue[0] < 35 && blue[1] < 35, "{blue:?}");

    // The v2 default changes visible timing at the first quarter of the overlap.
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&timeline).unwrap()).unwrap();
    document["version"] = json!(2);
    fs::write(&timeline, serde_json::to_vec(&document).unwrap()).unwrap();
    let eased_video = root.join("eased.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&timeline)
        .args([
            "--output",
            eased_video.to_str().unwrap(),
            "--backend",
            backend,
            "--quantizer",
            "20",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_eased_video = rve_media_oracle::Media::read(&eased_video).unwrap();
    let eased = verified_eased_video.rgb;
    assert_eq!(eased.len(), stride * 8);
    let linear_green = sample(3)[1];
    let eased_green = eased[3 * stride + 1];
    assert!(
        linear_green > eased_green.saturating_add(60),
        "linear {linear_green}, eased {eased_green}"
    );
    // Selecting chromatic-split must reach the encoder, rather than rendering the default flash.
    document["shader"] = json!("chromatic-split");
    fs::write(&timeline, serde_json::to_vec(&document).unwrap()).unwrap();
    let chromatic_video = root.join("chromatic.mp4");
    let result = Command::new(env!("CARGO_BIN_EXE_rve"))
        .arg("transition-render")
        .args(["--video-codec", "av1"])
        .arg(&timeline)
        .args([
            "--output",
            chromatic_video.to_str().unwrap(),
            "--backend",
            backend,
            "--quantizer",
            "20",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(metadata["transition"], "chromatic-split");
    // Decode actual output in-process, retaining every timestamp.
    let verified_chromatic_video = rve_media_oracle::Media::read(&chromatic_video).unwrap();
    let chromatic = verified_chromatic_video.rgb;
    assert_eq!(chromatic.len(), stride * 8);
    let purple = &chromatic[4 * stride..4 * stride + 3];
    assert!(
        purple[0] > 80 && purple[1] < 40 && purple[2] > 80,
        "{purple:?}"
    );
    let timestamps = verified_chromatic_video.pts.clone();
    let times = timestamps;
    assert_eq!(times.len(), 8);
    for (index, time) in times.iter().enumerate() {
        assert!((time - index as f64 / 30.0).abs() < 0.000_001);
    }
    for shader in ["whip-pan", "cinematic-zoom"] {
        document["shader"] = json!(shader);
        fs::write(&timeline, serde_json::to_vec(&document).unwrap()).unwrap();
        let path = root.join(format!("{shader}.mp4"));
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-render")
            .args(["--video-codec", "av1"])
            .arg(&timeline)
            .args([
                "--output",
                path.to_str().unwrap(),
                "--backend",
                backend,
                "--quantizer",
                "20",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let metadata: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(metadata["transition"], shader);
        // Decode actual output in-process, retaining every timestamp.
        let verified_path = rve_media_oracle::Media::read(&path).unwrap();
        let decoded = verified_path.rgb;
        assert_eq!(decoded.len(), stride * 8);
        assert_ne!(
            &decoded[4 * stride..5 * stride],
            &chromatic[4 * stride..5 * stride],
            "{shader} must produce a distinct decoded frame on this textured fixture"
        );
        let probe = verified_path.pts.clone();
        let values = probe;
        assert_eq!(values.len(), 8);
        for (i, time) in values.iter().enumerate() {
            assert!((time - i as f64 / 30.0).abs() < 0.000_001);
        }
    }
}
