//! Independently verify a four-scene AV1/PCM timeline with two transitions and a cut.
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn value(clip: usize, sample: u64) -> i16 {
    [9000, -6000, 7000, 2000][clip] + (sample % 251) as i16
}
fn write_wav(path: &Path, clip: usize) {
    let frames = 16_016u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&96_000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(frames * 2).to_le_bytes());
    for n in 0..frames {
        wav.extend_from_slice(&value(clip, u64::from(n)).to_le_bytes());
    }
    fs::write(path, wav).unwrap();
}

#[test]
fn multi_scene_video_audio_and_timestamps() {
    if std::env::var_os("RVE_VERIFY_MULTISCENE").is_none() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "multi-av-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    for (i, name) in ["a", "b", "c", "d"].iter().enumerate() {
        write_wav(&root.join(format!("{name}.wav")), i);
        let colors = [
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 0.0, 1.0],
        ];
        let scene = json!({"schema_version":3,"name":name,"width":32,"height":24,
            "fps":{"numerator":30000,"denominator":1001},"duration_frames":10,
            "background":colors[i],"fonts":[],"layers":[],
            "audio":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":format!("{name}.wav")}],
                "tracks":[{"id":"track","asset":"a","start_frame":0,"end_frame":10,"channel_map":[[1]]}],"word_cues":[]}});
        fs::write(
            root.join(format!("{name}.json")),
            serde_json::to_vec(&scene).unwrap(),
        )
        .unwrap();
    }
    let doc = json!({"version":3,"scenes":[
        {"scene":"a.json","start_frame":1,"duration_frames":6},
        {"scene":"b.json","start_frame":2,"duration_frames":5,"transition":{"frames":2,"shader":"flash-through-white","ease":"none"}},
        {"scene":"c.json","start_frame":1,"duration_frames":5,"transition":{"frames":2,"shader":"chromatic-split","ease":"none"}},
        {"scene":"d.json","start_frame":3,"duration_frames":3}]});
    let timeline = root.join("timeline.json");
    fs::write(&timeline, serde_json::to_vec(&doc).unwrap()).unwrap();
    let backend = if std::env::var_os("RVE_VERIFY_TRANSITION_GPU").is_some() {
        "gpu"
    } else {
        "cpu"
    };
    let run = |output: &Path| {
        Command::new(env!("CARGO_BIN_EXE_rve"))
            .arg("transition-render")
            .args(["--video-codec", "av1"])
            .arg(&timeline)
            .args(["--output", output.to_str().unwrap(), "--backend", backend])
            .output()
            .unwrap()
    };
    let protected = root.join("d.wav");
    let before = fs::read(&protected).unwrap();
    assert!(!run(&protected).status.success());
    assert_eq!(fs::read(&protected).unwrap(), before);
    assert!(!run(&timeline).status.success());
    let path = root.join("video.mp4");
    let result = run(&path);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(metadata["transitions"].as_array().unwrap().len(), 3);
    assert_eq!(metadata["transitions"][0]["shader"], "flash-through-white");
    assert_eq!(metadata["transitions"][1]["shader"], "chromatic-split");
    assert_eq!(metadata["transitions"][2]["type"], "cut");
    // Decode actual output in-process, retaining every timestamp.
    let verified_path = rve_media_oracle::Media::read(&path).unwrap();
    let probe = verified_path.pts.clone();
    let times = probe;
    assert_eq!(times.len(), 15);
    for (i, t) in times.iter().enumerate() {
        assert!((t - i as f64 * 1001.0 / 30000.0).abs() < 0.000_001);
    }
    let video = verified_path.rgb;
    let stride = 32 * 24 * 3;
    assert_eq!(video.len(), stride * 15);
    let color = |frame: usize| &video[frame * stride..frame * stride + 3];
    let red = color(0);
    assert!(red[0] > 210 && red[1] < 50 && red[2] < 50, "{red:?}");
    let white = color(5);
    assert!(white.iter().all(|v| *v > 210), "{white:?}");
    let green = color(6);
    assert!(
        green[1] > 210 && green[0] < 50 && green[2] < 50,
        "{green:?}"
    );
    let blue = color(10);
    assert!(blue[2] > 210 && blue[0] < 50 && blue[1] < 50, "{blue:?}");
    let yellow = color(12);
    assert!(
        yellow[0] > 200 && yellow[1] > 200 && yellow[2] < 50,
        "{yellow:?}"
    );
    let decoded = verified_path.samples;
    let samples = decoded;
    let tick = |frame: u64| frame * 48_000 * 1001 / 30_000;
    assert_eq!(samples.len() as u64, tick(15));
    let windows = [(0, 6, 1), (4, 9, 2), (7, 12, 1), (12, 15, 3)];
    for (n, sample) in samples.iter().enumerate() {
        let n = n as u64;
        let mut expected = 0.0_f64;
        for (i, &(start, end, source)) in windows.iter().enumerate() {
            let dst_start = tick(start);
            let dst_end = tick(end);
            let src_start = tick(source);
            let src_end = tick(source + end - start);
            if n < dst_start || n >= dst_start + (dst_end - dst_start).min(src_end - src_start) {
                continue;
            }
            let fade = |a: u64, b: u64| {
                (n.saturating_sub(tick(a)).min(tick(b) - tick(a))) as f64
                    / (tick(b) - tick(a)) as f64
            };
            let gain = match i {
                0 => 1.0 - fade(4, 6),
                1 => fade(4, 6) * (1.0 - fade(7, 9)),
                2 => fade(7, 9),
                _ => 1.0,
            };
            expected += f64::from(value(i, src_start + n - dst_start)) * gain;
        }
        let expected = (expected * 32767.0 / 32768.0).round() as i16;
        assert!(
            sample.abs_diff(expected) <= 1,
            "sample {n}: {sample} vs {expected}"
        );
    }
    // A global track stays on the master sample clock, including visual transitions.
    let global_scene = json!({"schema_version":3,"name":"global audio","width":32,"height":24,
        "fps":{"numerator":30000,"denominator":1001},"duration_frames":15,
        "background":[0,0,0,1],"fonts":[],"layers":[],
        "audio":{"sample_rate":48000,"channels":1,"assets":[{"id":"a","path":"d.wav"}],
        "tracks":[{"id":"music","asset":"a","start_frame":0,"end_frame":9,"channel_map":[[1]]}],"word_cues":[]}});
    fs::write(
        root.join("global.json"),
        serde_json::to_vec(&global_scene).unwrap(),
    )
    .unwrap();
    let mut global_doc = doc.clone();
    global_doc["audio_scene"] = json!("global.json");
    fs::write(&timeline, serde_json::to_vec(&global_doc).unwrap()).unwrap();
    let protected = root.join("global.json");
    let protected_bytes = fs::read(&protected).unwrap();
    assert!(!run(&protected).status.success());
    assert_eq!(fs::read(&protected).unwrap(), protected_bytes);
    let global_video = root.join("global-video.mp4");
    let result = run(&global_video);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    // Decode actual output in-process, retaining every timestamp.
    let verified_global_video = rve_media_oracle::Media::read(&global_video).unwrap();
    let decoded = verified_global_video.samples;
    let mixed = decoded;
    assert_eq!(mixed.len(), samples.len());
    for (n, (&actual, &original)) in mixed.iter().zip(&samples).enumerate() {
        let music = if (n as u64) < tick(9) {
            f64::from(value(3, n as u64)) * 32767.0 / 32768.0
        } else {
            0.0
        };
        let expected = (f64::from(original) + music).round() as i16;
        assert!(
            actual.abs_diff(expected) <= 2,
            "global sample {n}: {actual} vs {expected}"
        );
    }
}
