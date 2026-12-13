//! Separate per-track time-aligned WAV stem exporter (`rve audio-stems`), inspired by
//! OpenMontage / NLE stem handoff workflows.
//!
//! Exports every track in `scene.audio.tracks` as an isolated full-duration PCM16 WAV file
//! aligned to scene frame 0 so editors can drop all stems straight into a DAW or NLE without
//! re-syncing.

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use clap::Args;
use rve_audio::{AudioSource, Pcm16Quantization, quantize_pcm16_sample};
use rve_project::Project;
use serde_json::{Value, json};

#[derive(Args)]
pub(crate) struct AudioStems {
    /// Input scene JSON path.
    pub(crate) scene: PathBuf,
    /// Destination for new time-aligned WAV stems. Existing files are never replaced.
    #[arg(long)]
    pub(crate) dir: PathBuf,
    /// Quantize PCM16 samples with exact round-half-away-from-zero scaling instead of legacy scaling.
    #[arg(long)]
    pub(crate) pcm16_exact: bool,
    /// Repeat ROLE=TRACK to group takes by speaker. Only assigned tracks are exported.
    #[arg(long, value_name = "ROLE=TRACK")]
    pub(crate) speaker: Vec<String>,
}

pub(crate) fn run(args: AudioStems) -> Result<Value, Box<dyn Error>> {
    let project = Project::open(&args.scene)?;
    let quant = if args.pcm16_exact {
        Pcm16Quantization::ExactCodes
    } else {
        Pcm16Quantization::Legacy
    };
    export_stems(&project, &args.dir, quant, &args.speaker)
}

fn sanitize_stem_filename(track_id: &str, index: usize) -> String {
    let mut out = String::with_capacity(track_id.len());
    for ch in track_id.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        format!("stem_{:02}", index + 1)
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn encode_pcm16_wav_bytes(
    sample_rate: u32,
    channels: u16,
    samples: &[i16],
) -> Result<Vec<u8>, Box<dyn Error>> {
    let data_bytes = u32::try_from(samples.len().saturating_mul(2))
        .map_err(|_| "stem PCM audio exceeds 4 GiB WAV container limit")?;
    let byte_rate = sample_rate
        .checked_mul(u32::from(channels))
        .and_then(|v| v.checked_mul(2))
        .ok_or("WAV byte rate overflow")?;
    let block_align = channels.checked_mul(2).ok_or("WAV block align overflow")?;
    let riff_size = data_bytes
        .checked_add(36)
        .ok_or("WAV RIFF chunk size overflow")?;

    let mut bytes = Vec::with_capacity(44 + data_bytes as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&byte_rate.to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(bytes)
}

// Keep the original scene order inside each voice. Floating-point summation
// must not depend on the order in which the user named the takes.
fn stem_groups<'a>(
    tracks: &'a [rve_scene::AudioTrack],
    speakers: &[String],
) -> Result<Vec<(String, Vec<&'a rve_scene::AudioTrack>)>, String> {
    if speakers.is_empty() {
        return Ok(tracks.iter().map(|t| (t.id.clone(), vec![t])).collect());
    }
    let mut assignments = std::collections::HashMap::new();
    let mut groups = std::collections::BTreeMap::<&str, Vec<_>>::new();
    for mapping in speakers {
        let (name, id) = mapping.split_once('=').ok_or("expected ROLE=TRACK")?;
        if name.trim().is_empty()
            || name.trim() != name
            || name.len() > 96
            || name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
            || id.is_empty()
        {
            return Err(format!("invalid speaker assignment: {mapping}"));
        }
        if assignments.insert(id, name).is_some() {
            return Err(format!("track assigned twice: {id}"));
        }
    }
    for t in tracks {
        if let Some(name) = assignments.remove(t.id.as_str()) {
            groups.entry(name).or_default().push(t);
        }
    }
    if !assignments.is_empty() {
        return Err(format!(
            "unknown audio track: {}",
            assignments.keys().min().unwrap()
        ));
    }
    Ok(groups
        .into_iter()
        .map(|(n, ts)| (n.to_owned(), ts))
        .collect())
}

pub(crate) fn export_stems(
    project: &Project,
    dir: &Path,
    quantization: Pcm16Quantization,
    speakers: &[String],
) -> Result<Value, Box<dyn Error>> {
    let audio = project
        .scene
        .audio
        .as_ref()
        .ok_or("scene has no `audio` timeline to export as stems")?;
    if audio.tracks.is_empty() {
        return Err("scene `audio.tracks` is empty; no stems to export".into());
    }

    // Plan and check all destination filenames before creating or writing any file.
    let mut used_names = HashSet::new();
    let groups = stem_groups(&audio.tracks, speakers)?;
    let mut targets = Vec::with_capacity(groups.len());
    for (idx, (name, _)) in groups.iter().enumerate() {
        let base = sanitize_stem_filename(name, idx);
        let mut candidate = format!("{base}.wav");
        let mut suffix = idx + 1;
        while !used_names.insert(candidate.to_ascii_lowercase()) {
            candidate = format!("{base}_{suffix:02}.wav");
            suffix += 1;
        }
        let path = dir.join(&candidate);
        if path.exists() {
            return Err(format!(
                "refusing to overwrite existing stem file {}",
                path.display()
            )
            .into());
        }
        targets.push((candidate, path));
    }

    fs::create_dir_all(dir)?;

    let channels = usize::from(audio.channels);
    let mut stem_reports = Vec::with_capacity(groups.len());

    // Reuse the visual graph for every group. Only the audio placements change.
    let mut single_scene = project.scene.clone();
    for ((name, tracks), (filename, path)) in groups.into_iter().zip(targets) {
        if let Some(single_audio) = single_scene.audio.as_mut() {
            single_audio.tracks = tracks.iter().copied().cloned().collect();
        }
        let mut source = project
            .audio_inputs
            .timeline_source_cancellable(&single_scene, || false)?;

        let mut pcm = Vec::new();
        let mut peak_abs = 0.0_f64;
        while let Some(block) = source.read_block_cancellable(4096, &mut || false)? {
            for &sample in &block.samples {
                let a = f64::from(sample).abs();
                if a > peak_abs {
                    peak_abs = a;
                }
                pcm.push(quantize_pcm16_sample(sample, quantization));
            }
        }

        let wav_bytes = encode_pcm16_wav_bytes(audio.sample_rate, audio.channels, &pcm)?;
        rve_project::atomic_write_new(&path, &wav_bytes)?;

        let peak_dbfs = if peak_abs > 1e-12 {
            20.0 * peak_abs.log10()
        } else {
            -120.0
        };
        let sample_frames = pcm.len() / channels.max(1);
        let mut report = json!({
            "file": filename,
            "path": fs::canonicalize(&path)?,
            "start_frame": tracks.iter().map(|t| t.start_frame).min(),
            "end_frame": tracks.iter().map(|t| t.end_frame).max(),
            "sample_frames": sample_frames,
            "bytes_written": wav_bytes.len(),
            "peak_dbfs": (peak_dbfs * 100.0).round() / 100.0,
        });
        if speakers.is_empty() {
            report["track_id"] = json!(tracks[0].id);
            report["asset"] = json!(tracks[0].asset);
        } else {
            report["speaker"] = json!(name);
            report["track_ids"] = json!(tracks.iter().map(|t| &t.id).collect::<Vec<_>>());
        }
        stem_reports.push(report);
    }

    Ok(json!({
        "dir": fs::canonicalize(dir)?,
        "sample_rate": audio.sample_rate,
        "channels": audio.channels,
        "stem_count": stem_reports.len(),
        "stems": stem_reports,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir =
                std::env::temp_dir().join(format!("rve-cli-{tag}-{}-{nanos}", std::process::id()));
            fs::create_dir_all(&dir).expect("create test dir");
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_sine_wav(path: &Path, sample_rate: u32, frames: usize, freq_hz: f64) {
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f64 / f64::from(sample_rate);
            let v = (2.0 * std::f64::consts::PI * freq_hz * t).sin() * 0.5;
            let q = (v * 32767.0).round() as i16;
            samples.push(q);
            samples.push(q);
        }
        let bytes = encode_pcm16_wav_bytes(sample_rate, 2, &samples).expect("encode test wav");
        fs::write(path, bytes).expect("write test wav");
    }

    #[test]
    fn speaker_energy_tracks_fractional_frames_in_opposite_phase_stereo() {
        use rve_compose::library::{ActingKey, speaker_dialogue};
        let tmp = TestDir::new("fractional-voice");
        let doc = json!({
            "schema_version":rve_scene::SCHEMA_VERSION,"name":"phase","width":64,"height":64,
            "fps":{"numerator":30000,"denominator":1001},"duration_frames":4,
            "background":[0,0,0,1],"fonts":[],"layers":[],
            "audio":{"sample_rate":48000,"channels":2,
                "assets":[{"id":"line","path":"take.wav"}],
                "tracks":[{"id":"actor","asset":"line","start_frame":1,"end_frame":3,
                    "channel_map":[[1,0],[0,1]]}]}
        });
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap();
        // Floor boundaries for 48 kHz and 30000/1001 fps are 0,1601,3203,4804,6406.
        let mut pcm = vec![0i16; 6406 * 2];
        for frame in [1601, 4803] {
            pcm[frame * 2] = 16384;
            pcm[frame * 2 + 1] = -16384;
        }
        let stem = tmp.path().join("take.wav");
        fs::write(&stem, encode_pcm16_wav_bytes(48000, 2, &pcm).unwrap()).unwrap();
        let acting = [ActingKey {
            frame: 0,
            blink: 0.,
            smile: 0.,
            grip: 0.,
            jaw: 0.,
        }];
        let keys = speaker_dialogue(&scene, &stem, &["actor"], &acting, 0., 0.01).unwrap();
        assert_eq!(
            keys.iter().map(|k| k.jaw > 0.).collect::<Vec<_>>(),
            [false, true, true, false]
        );
        assert!(speaker_dialogue(&scene, &stem, &["other"], &acting, 0., 0.01).is_err());
        let short = tmp.path().join("short.wav");
        fs::write(
            &short,
            encode_pcm16_wav_bytes(48000, 2, &pcm[..12810]).unwrap(),
        )
        .unwrap();
        assert!(speaker_dialogue(&scene, &short, &["actor"], &acting, 0., 0.01).is_err());
    }

    #[test]
    fn exports_isolated_time_aligned_stems_per_track() {
        let tmp = TestDir::new("audio-stems");
        let voice_path = tmp.path().join("voice.wav");
        let music_path = tmp.path().join("music.wav");
        write_sine_wav(&voice_path, 48_000, 24_000, 440.0);
        write_sine_wav(&music_path, 48_000, 24_000, 220.0);

        let scene_json = json!({
            "schema_version": rve_scene::SCHEMA_VERSION,
            "name": "audio-stems-test",
            "width": 64,
            "height": 64,
            "fps": {"numerator": 30, "denominator": 1},
            "duration_frames": 30,
            "background": [0.0, 0.0, 0.0, 1.0],
            "fonts": [],
            "layers": [],
            "audio": {
                "sample_rate": 48000,
                "channels": 2,
                "assets": [
                    {"id": "voice", "path": "voice.wav"},
                    {"id": "music", "path": "music.wav"}
                ],
                "tracks": [
                    {
                        "id": "track-voice",
                        "asset": "voice",
                        "start_frame": 0,
                        "end_frame": 15,
                        "gain": 1.0,
                        "channel_map": [[1.0, 0.0], [0.0, 1.0]]
                    },
                    {
                        "id": "track-music",
                        "asset": "music",
                        "start_frame": 15,
                        "end_frame": 30,
                        "gain": 0.8,
                        "channel_map": [[1.0, 0.0], [0.0, 1.0]]
                    }
                ]
            }
        });
        let scene_path = tmp.path().join("scene.json");
        fs::write(
            &scene_path,
            serde_json::to_vec_pretty(&scene_json).expect("serialize scene"),
        )
        .expect("write scene");

        let project = Project::open(&scene_path).expect("open project");
        let out_dir = tmp.path().join("stems");
        let report =
            export_stems(&project, &out_dir, Pcm16Quantization::Legacy, &[]).expect("export stems");

        assert_eq!(report["stem_count"], json!(2));
        assert_eq!(report["stems"][0]["file"], json!("track-voice.wav"));
        assert_eq!(report["stems"][1]["file"], json!("track-music.wav"));
        assert_eq!(report["stems"][0]["sample_frames"], json!(48_000));
        assert_eq!(report["stems"][1]["sample_frames"], json!(48_000));

        // Both files are full 1-second aligned WAVs; voice stem is silent in the second half
        // and music stem is silent in the first half.
        let voice_bytes = fs::read(out_dir.join("track-voice.wav")).expect("read voice stem");
        let music_bytes = fs::read(out_dir.join("track-music.wav")).expect("read music stem");
        assert_eq!(&voice_bytes[0..4], b"RIFF");
        assert_eq!(&music_bytes[0..4], b"RIFF");
        let pcm_data_len = 48_000 * 2 * 2;
        assert_eq!(voice_bytes.len(), 44 + pcm_data_len);
        assert_eq!(music_bytes.len(), 44 + pcm_data_len);

        let mid = 44 + pcm_data_len / 2;
        let voice_first_nonzero = voice_bytes[44..mid].iter().any(|&b| b != 0);
        let voice_second_silent = voice_bytes[mid..].iter().all(|&b| b == 0);
        let music_first_silent = music_bytes[44..mid].iter().all(|&b| b == 0);
        let music_second_nonzero = music_bytes[mid..].iter().any(|&b| b != 0);
        assert!(voice_first_nonzero && voice_second_silent);
        assert!(music_first_silent && music_second_nonzero);

        // Insert a second line during narration and retain an isolated copy
        // of each placement as a sample-accurate oracle.
        let mut dialog = scene_json;
        let mut second = dialog["audio"]["tracks"][0].clone();
        second["id"] = json!("return");
        second["start_frame"] = json!(20);
        second["end_frame"] = json!(30);
        dialog["audio"]["tracks"]
            .as_array_mut()
            .unwrap()
            .push(second);
        let path = tmp.path().join("dialog.json");
        fs::write(&path, serde_json::to_vec(&dialog).unwrap()).unwrap();
        let project = Project::open(&path).unwrap();
        let mix = |dir: &str, roles: &[&str]| {
            export_stems(
                &project,
                &tmp.path().join(dir),
                Pcm16Quantization::Legacy,
                &roles.iter().map(|r| r.to_string()).collect::<Vec<_>>(),
            )
        };
        for invalid in [
            vec!["Ada=missing"],
            vec!["Ada=return", "Ece=return"],
            vec!["=return"],
            vec!["../Ada=return"],
        ] {
            assert!(mix("invalid", &invalid).is_err());
            assert!(!tmp.path().join("invalid").exists());
        }
        let roles = ["Ada=return", "Narrator=track-music", "Ada=track-voice"];
        let report = mix("cast", &roles).unwrap();
        assert_eq!(
            report["stems"][0]["track_ids"],
            json!(["track-voice", "return"])
        );
        assert_eq!(report["stem_count"], 2);
        let ada = fs::read(tmp.path().join("cast/Ada.wav")).unwrap();
        let narrator = fs::read(tmp.path().join("cast/Narrator.wav")).unwrap();
        // Follow the exported stem into the actual Compose performer.
        use rve_compose::library::{ActingKey, speaker_dialogue};
        let acting = [ActingKey {
            frame: 0,
            blink: 0.25,
            smile: 0.3,
            grip: 0.75,
            jaw: 0.,
        }];
        let avatar = |file: &str, ids: &[&str]| {
            speaker_dialogue(
                &project.scene,
                tmp.path().join("cast").join(file),
                ids,
                &acting,
                0.01,
                0.3,
            )
        };
        let keys = avatar("Ada.wav", &["track-voice", "return"]).unwrap();
        assert_eq!(keys.len(), 30);
        for key in &keys {
            assert_eq!(key.jaw > 0., !(15..20).contains(&key.frame));
            assert_eq!((key.blink, key.smile, key.grip), (0.25, 0.3, 0.75));
        }
        assert_eq!(keys[0].jaw, keys[20].jaw);
        assert!(avatar("Narrator.wav", &["track-voice", "return"]).is_err());
        assert!(avatar("Ada.wav", &["track-voice"]).is_err());
        assert_eq!(narrator, music_bytes);
        let start = 44 + 20 * 1600 * 4;
        assert_eq!(&ada[..mid], &voice_bytes[..mid]);
        assert!(ada[mid..start].iter().all(|&b| b == 0));
        assert_eq!(&ada[start..], &voice_bytes[44..44 + ada.len() - start]);
        assert!(mix("cast", &roles).is_err());
        let solo = mix("solo", &["Ada=track-voice"]).unwrap();
        assert_eq!(solo["stem_count"], 1);
        assert_eq!(
            fs::read(tmp.path().join("solo/Ada.wav")).unwrap(),
            voice_bytes
        );
    }
}
