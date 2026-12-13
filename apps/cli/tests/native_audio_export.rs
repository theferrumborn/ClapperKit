//! Exercise the real CLI without any external codec programs on PATH.
#![cfg(target_os = "macos")]
use serde_json::json;
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn word(b: &[u8]) -> usize {
    u32::from_be_bytes(b[..4].try_into().unwrap()) as usize
}
fn child<'a>(mut data: &'a [u8], kind: &[u8; 4], mut skip: usize) -> &'a [u8] {
    while !data.is_empty() {
        let len = word(data);
        assert!(len >= 8 && len <= data.len());
        if &data[4..8] == kind {
            if skip == 0 {
                return &data[8..len];
            }
            skip -= 1;
        }
        data = &data[len..];
    }
    panic!("missing atom {kind:?}")
}

#[test]
fn native_aac_export_preserves_fractional_trim_and_transition() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "native-audio-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    fs::create_dir_all(&root).unwrap();
    let tick = |f: usize| f * 48000 * 1001 / 30000;
    let frames = tick(10);
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + frames as u32 * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 1, 0]);
    wav.extend(48000u32.to_le_bytes());
    wav.extend(96000u32.to_le_bytes());
    wav.extend([2, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend((frames as u32 * 2).to_le_bytes());
    for i in 0..frames {
        let x = if (tick(4)..tick(5)).contains(&i) {
            (14000. * (i as f32 * 0.12).sin()) as i16
        } else {
            0
        };
        wav.extend(x.to_le_bytes());
    }
    fs::write(root.join("tone.wav"), wav).unwrap();
    let scene = json!({"schema_version":35,"name":"aac","width":128,"height":96,"fps":{"numerator":30000,"denominator":1001},"duration_frames":10,"background":[0.1,0.2,0.3,1],"fonts":[],"layers":[],"audio":{"sample_rate":48000,"channels":1,"assets":[{"id":"tone","path":"tone.wav"}],"tracks":[{"id":"one","asset":"tone","start_frame":0,"end_frame":10,"channel_map":[[1]]}]}});
    fs::write(root.join("scene.json"), scene.to_string()).unwrap();
    let timeline = json!({"version":1,"from":{"scene":"scene.json","start_frame":1,"duration_frames":6},"to":{"scene":"scene.json","start_frame":1,"duration_frames":6},"transition_frames":4});
    fs::write(root.join("timeline.json"), timeline.to_string()).unwrap();
    for (args, name, n) in [
        (
            &[
                "render",
                "scene.json",
                "--range",
                "1..9",
                "--no-frame-cache",
            ][..],
            "trim.mp4",
            tick(9) - tick(1),
        ),
        (
            &["transition-render", "timeline.json"][..],
            "transition.mp4",
            tick(8),
        ),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_rve"))
            .current_dir(&root)
            .env("PATH", root.join("empty"))
            .env("RVE_H264_MODE", "direct")
            .env("RVE_H264_DRIVER", "videotoolbox")
            .env("RVE_NATIVE_APPLE", "1")
            .args(args)
            .args(["--output", name, "--backend", "cpu"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        // Check the final multiplex with separate Rust H.264 and AAC decoders.
        let independent = rve_media_oracle::Media::read(root.join(name)).unwrap();
        assert_eq!(independent.pts.len(), 8);
        assert_eq!((independent.width, independent.height), (128, 96));
        for (i, t) in independent.pts.iter().enumerate() {
            assert!((t - i as f64 * 1001. / 30000.).abs() < 1e-9);
        }
        assert_eq!(independent.samples.len(), n);
        let start = independent
            .samples
            .iter()
            .position(|x| x.unsigned_abs() > 3276)
            .unwrap();
        assert!(start.abs_diff(tick(4) - tick(1)) < 10);
        let bytes = fs::read(root.join(name)).unwrap();
        let movie = child(&bytes, b"moov", 0);
        let track = child(movie, b"trak", 1);
        let edit = child(child(track, b"edts", 0), b"elst", 0);
        assert_eq!(word(&edit[12..]), 8 * 1001);
        // An unrelated edit duration must be detected even when the payload still decodes.
        let mut damaged = bytes.clone();
        let at = edit.as_ptr() as usize - bytes.as_ptr() as usize + 12;
        damaged[at..at + 4].copy_from_slice(&1001u32.to_be_bytes());
        let broken = root.join(format!("wrong-duration-{name}"));
        fs::write(&broken, damaged).unwrap();
        assert!(rve_media_oracle::Media::read(broken).is_err());
        let delay = word(&edit[20..]);
        assert_eq!(delay, 1024);
        let media = child(track, b"mdia", 0);
        let head = child(media, b"mdhd", 0);
        assert_eq!(word(&head[20..]), 48000);
        assert_eq!(word(&head[28..]), n + delay);
        let table = child(child(media, b"minf", 0), b"stbl", 0);
        let sizes = child(table, b"stsz", 0);
        let mut pos = word(&child(table, b"co64", 0)[12..]);
        let mut decoder = rusty_aac::AacDecoder::with_config_bytes(&[0x11, 0x88]).unwrap();
        let mut samples = vec![];
        for size in sizes[12..].chunks_exact(4) {
            let end = pos + word(size);
            samples.extend(decoder.decode(&bytes[pos..end], None).unwrap().samples);
            pos = end;
        }
        assert_eq!(pos, bytes.len());
        let presented = &samples[delay..delay + n];
        let first = presented.iter().position(|v| v.abs() > 0.1).unwrap();
        assert!(
            first.abs_diff(tick(4) - tick(1)) < 10,
            "signal displaced: {first}"
        );
    }
}
