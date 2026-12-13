use super::*;
use std::{
    fs,
    io::{BufWriter, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn specification() -> Value {
    json!({"fps_num":3,"fps_den":2,"frame_count":6,"sample_rate":1000,
        "pulses":[{"frame":1,"text":"I\u{0307}şık","cue_end_frame":2},
            {"frame":4,"text":"נֹעַ","cue_end_sample":4000}]})
}

fn video() -> Value {
    json!({"frames":6,"width":64,"height":48,"codec_fourcc":"av01","all_pts_strictly_increasing":true,
        "all_expected_pts_exact":true,"first_pts":{"value":0,"timescale":3},"last_pts":{"value":10,"timescale":3},
        "container_duration":{"value":4,"timescale":1},"all_decoded_sample_durations_exact":null,
        "samples":(0..6).map(|frame|json!({"frame":frame,"pts":{"value":frame*2,"timescale":3},
            "center_bgra":if [1,4].contains(&frame) {[255,255,255,255]} else {[0,0,0,255]}})).collect::<Vec<_>>()})
}

fn scene() -> Value {
    // Hand-authored sample indices deliberately do not call the spec or production clock helpers.
    json!({"schema_version":7,"width":64,"height":48,"fps":{"numerator":3,"denominator":2},
        "duration_frames":6,"audio":{"sample_rate":1000,"channels":1,"word_cues":[
            {"text":"I\u{0307}şık","start_sample":666,"end_sample":1333},
            {"text":"נֹעַ","start_sample":2666,"end_sample":4000}]}})
}

fn sandbox() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "verify-sync-spec-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

fn write_pcm(path: &Path, shift: u64) {
    let mut writer = BufWriter::new(File::create(path).unwrap());
    let total = 4000_u32;
    let bytes = total * 2;
    // Ordinary RIFF/PCM16 bytes form an oracle independent of the engine's WAV sink and mixer.
    writer.write_all(b"RIFF").unwrap();
    writer.write_all(&(bytes + 36).to_le_bytes()).unwrap();
    writer.write_all(b"WAVEfmt ").unwrap();
    writer.write_all(&16_u32.to_le_bytes()).unwrap();
    writer.write_all(&1_u16.to_le_bytes()).unwrap();
    writer.write_all(&1_u16.to_le_bytes()).unwrap();
    writer.write_all(&1000_u32.to_le_bytes()).unwrap();
    writer.write_all(&2000_u32.to_le_bytes()).unwrap();
    writer.write_all(&2_u16.to_le_bytes()).unwrap();
    writer.write_all(&16_u16.to_le_bytes()).unwrap();
    writer.write_all(b"data").unwrap();
    writer.write_all(&bytes.to_le_bytes()).unwrap();
    for sample in 0..u64::from(total) {
        let active = [666_u64, 2666]
            .iter()
            .any(|start| (start + shift..start + shift + 4).contains(&sample));
        writer
            .write_all(&(if active { 16384_i16 } else { 0 }).to_le_bytes())
            .unwrap();
    }
    writer.flush().unwrap();
}

fn fixture(root: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let wav = root.join("out.wav");
    let report = root.join("video.json");
    let source = root.join("scene.json");
    let spec = root.join("spec.json");
    write_pcm(&wav, 0);
    write_json(&report, &video());
    write_json(&source, &scene());
    write_json(&spec, &specification());
    (wav, report, source, spec)
}

#[test]
fn independent_fractional_sample_and_cue_oracle_reads_every_finalized_sample() {
    let root = sandbox();
    let (wav, report, source, spec) = fixture(&root);
    let value = verify(&wav, &report, &source, &spec).unwrap();
    assert_eq!(value["decoded_sample_frames"], 4000);
    assert_eq!(value["sampled_video_centers_checked"], 6);
    assert_eq!(value["alignments"][0]["pulse_start_sample"], 666);
    assert_eq!(value["alignments"][0]["manual_cue"]["end_sample"], 1333);
    assert_eq!(
        value["alignments"][0]["signed_difference_samples"]["numerator"],
        -2
    );
    assert_eq!(
        value["alignments"][0]["signed_difference_samples"]["denominator"],
        3
    );
    assert_eq!(value["terminal_difference_samples"]["numerator"], 0);
    assert!(value["decoded_sample_duration_exact"].is_null());
    write_pcm(&wav, 1);
    assert!(
        verify(&wav, &report, &source, &spec)
            .unwrap_err()
            .contains("decoded sample666")
    );
    write_pcm(&wav, 0);
    let file = fs::OpenOptions::new().write(true).open(&wav).unwrap();
    file.set_len(file.metadata().unwrap().len() - 1).unwrap();
    drop(file);
    assert!(verify(&wav, &report, &source, &spec).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn every_center_pts_and_terminal_duration_must_match_including_nonflash_neighbors() {
    let spec = Spec::parse(&specification()).unwrap();
    assert!(verify_video(&video(), 64, 48, &spec).is_ok());
    for frame in [1, 2, 4] {
        let mut value = video();
        value["samples"][frame]["center_bgra"] = if frame == 2 {
            json!([255, 255, 255, 255])
        } else {
            json!([0, 0, 0, 255])
        };
        assert!(verify_video(&value, 64, 48, &spec).is_err());
    }
    let mut value = video();
    value["samples"].as_array_mut().unwrap().remove(3);
    assert!(verify_video(&value, 64, 48, &spec).is_err());
    let mut value = video();
    value["samples"][3]["frame"] = 2.into();
    assert!(verify_video(&value, 64, 48, &spec).is_err());
    let mut value = video();
    value["samples"][3]["pts"]["value"] = 7.into();
    assert!(verify_video(&value, 64, 48, &spec).is_err());
    for field in ["first_pts", "last_pts", "container_duration"] {
        let mut value = video();
        value[field]["value"] = 99.into();
        assert!(verify_video(&value, 64, 48, &spec).is_err());
    }
}

#[test]
fn cue_text_and_end_are_exact_including_decomposed_utf8() {
    let root = sandbox();
    let (wav, report, source, spec) = fixture(&root);
    let mut value = scene();
    value["audio"]["word_cues"][0]["text"] = "İşık".into();
    write_json(&source, &value);
    assert!(
        verify(&wav, &report, &source, &spec)
            .unwrap_err()
            .contains("UTF-8 cue0")
    );
    let mut value = scene();
    value["audio"]["word_cues"][0]["end_sample"] = 667.into();
    write_json(&source, &value);
    assert!(
        verify(&wav, &report, &source, &spec)
            .unwrap_err()
            .contains("UTF-8 cue0")
    );
    let mut value = scene();
    value["fps"]["numerator"] = 4.into();
    write_json(&source, &value);
    assert!(verify(&wav, &report, &source, &spec).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn malformed_refs_types_order_intervals_and_resource_limits_fail_before_decode() {
    let mut cases = Vec::new();
    for (key, value) in [
        ("fps_num", json!(0)),
        ("fps_den", json!(0)),
        ("frame_count", json!(1025)),
        ("sample_rate", json!(384001)),
        ("fps_num", json!(3.0)),
        ("unknown", json!(1)),
    ] {
        let mut changed = specification();
        changed[key] = value;
        cases.push(changed);
    }
    for field in ["cue_end_frame", "cue_end_sample"] {
        let mut changed = specification();
        changed["pulses"][0][field] = 99999.into();
        cases.push(changed);
    }
    let mut changed = specification();
    changed["pulses"][0]
        .as_object_mut()
        .unwrap()
        .remove("cue_end_frame");
    cases.push(changed);
    let mut changed = specification();
    changed["pulses"][0]["typo"] = 1.into();
    cases.push(changed);
    let mut changed = specification();
    changed["pulses"][1]["frame"] = 1.into();
    cases.push(changed);
    let mut changed = specification();
    changed["pulses"][0]["cue_end_frame"] = 5.into();
    cases.push(changed);
    let mut changed = specification();
    changed["pulses"][0]["text"] = " ".into();
    cases.push(changed);
    let mut changed = specification();
    changed["pulses"] = json!([]);
    cases.push(changed);
    let mut changed = specification();
    changed["fps_num"] = 1.into();
    changed["fps_den"] = u32::MAX.into();
    cases.push(changed);
    for value in cases {
        assert!(
            Spec::parse(&value).is_err(),
            "unexpectedly accepted {value}"
        );
    }
    let large = Spec {
        fps_num: 1,
        fps_den: u64::MAX,
        frame_count: 1,
        sample_rate: u64::MAX,
        sample_count: 1,
        pulses: Vec::new(),
    };
    assert!(large.floor_sample(u64::MAX).is_err());
    let root = sandbox();
    let path = root.join("invalid-spec.json");
    fs::write(&path, vec![b' '; SPEC_BYTES as usize + 1]).unwrap();
    assert!(Spec::read(&path).unwrap_err().contains("64KiB"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn duplicate_fields_are_rejected_after_json_escape_decoding() {
    for bytes in [
        br#"{"fps_num":3,"fps_num":4}"#.as_slice(),
        br#"{"fps_num":3,"\u0066ps_num":4}"#.as_slice(),
        br#"{"pulses":[{"frame":1,"frame":2}]}"#.as_slice(),
    ] {
        let _: Value = serde_json::from_slice(bytes).unwrap();
        assert!(reject_duplicates(bytes).is_err());
    }
    let valid = serde_json::to_vec(&specification()).unwrap();
    assert!(reject_duplicates(&valid).is_ok());
    assert!(reject_duplicates(br#"{"first":"{\"not-a-key\":0}","second":"[ ] , :"}"#).is_ok());
}

#[test]
fn long_mode_requires_each_pulse_neighbor_and_full_pts_receipt() {
    let source = json!({"fps_num":1,"fps_den":1,"frame_count":2000,"sample_rate":1000,
        "pulses":[{"frame":123,"text":"first","cue_end_sample":123004},
                  {"frame":1500,"text":"last","cue_end_sample":1500004}]});
    assert!(Spec::parse(&source).is_err());
    let spec = Spec::parse_with_mode(&source, true).unwrap();
    let indices = [0_u64, 122, 123, 124, 1499, 1500, 1501, 1999];
    let report = json!({"frames":2000,"width":64,"height":48,"codec_fourcc":"av01",
        "all_pts_strictly_increasing":true,"all_expected_pts_exact":true,
        "first_pts":{"value":0,"timescale":1},"last_pts":{"value":1999,"timescale":1},
        "container_duration":{"value":2000,"timescale":1},
        "samples":indices.iter().map(|&frame| json!({"frame":frame,"pts":{"value":frame,"timescale":1},
            "center_bgra":if frame==123 || frame==1500 {[255,255,255,255]} else {[0,0,0,255]}})).collect::<Vec<_>>()});
    assert_eq!(
        verify_video_with_mode(&report, 64, 48, &spec, true)
            .unwrap()
            .len(),
        8
    );
    assert!(verify_video(&report, 64, 48, &spec).is_err());
    let mut missing = report.clone();
    missing["samples"].as_array_mut().unwrap().remove(1);
    assert!(verify_video_with_mode(&missing, 64, 48, &spec, true).is_err());
    let mut wrong = report.clone();
    wrong["samples"][1]["center_bgra"] = json!([255, 255, 255, 255]);
    assert!(verify_video_with_mode(&wrong, 64, 48, &spec, true).is_err());
    let mut unproven = report.clone();
    unproven["all_expected_pts_exact"] = false.into();
    assert!(verify_video_with_mode(&unproven, 64, 48, &spec, true).is_err());
    let mut excess = source.clone();
    excess["frame_count"] = json!(LONG_MAX_FRAMES + 1);
    assert!(Spec::parse_with_mode(&excess, true).is_err());
}

#[test]
fn selected_mode_still_reads_and_validates_every_wav_sample() {
    let root = sandbox();
    let (wav, report, source, spec) = fixture(&root);
    let result = verify_with_mode(&wav, &report, &source, &spec, true).unwrap();
    assert_eq!(result["decoded_sample_frames"], 4000);
    assert_eq!(result["all_wav_samples_checked"], true);
    assert!(
        result["scope"]
            .as_str()
            .unwrap()
            .contains("Unselected centers")
    );
    write_pcm(&wav, 1);
    assert!(
        verify_with_mode(&wav, &report, &source, &spec, true)
            .unwrap_err()
            .contains("decoded sample666")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn selected_mode_accepts_only_matching_full_center_attestation() {
    let root = sandbox();
    let (wav, report, source, spec) = fixture(&root);
    let mut value = video();
    value["center_schedule"] = json!({"checked_frames":6,"flash_frames":[1,4],"matched_flashes":2,"white_min":240,"black_max":16,"alpha_min":240});
    write_json(&report, &value);
    let result = verify_with_mode(&wav, &report, &source, &spec, true).unwrap();
    assert_eq!(result["all_video_centers_checked"], true);
    value["center_schedule"]["flash_frames"] = json!([1, 3]);
    write_json(&report, &value);
    assert!(verify_with_mode(&wav, &report, &source, &spec, true).is_err());
    value["center_schedule"]["flash_frames"] = json!([1, 4]);
    value["center_schedule"]["checked_frames"] = 5.into();
    write_json(&report, &value);
    assert!(verify_with_mode(&wav, &report, &source, &spec, true).is_err());
    fs::remove_dir_all(root).unwrap();
}
