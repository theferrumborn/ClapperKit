//! Read-only declaration audit backed by the project's captured input snapshots.

use rve_project::Project;
use serde_json::{Value, json};
use std::{collections::BTreeMap, error::Error, io};

pub(super) fn report(project: &Project, sizes: bool) -> Result<Value, Box<dyn Error>> {
    let mut inputs = Vec::new();
    // IDs are unique within a role; the same ID in different roles stays distinct.
    for (role, declarations, hashes) in [
        (
            "font",
            project
                .scene
                .fonts
                .iter()
                .map(|item| (&item.id, &item.path))
                .collect::<Vec<_>>(),
            &project.asset_hashes,
        ),
        (
            "visual",
            project
                .scene
                .assets
                .iter()
                .map(|item| (&item.id, &item.path))
                .collect(),
            &project.media_asset_hashes,
        ),
        (
            "audio",
            project
                .scene
                .audio
                .iter()
                .flat_map(|audio| &audio.assets)
                .map(|item| (&item.id, &item.path))
                .collect(),
            &project.audio_asset_hashes,
        ),
    ] {
        let captured: BTreeMap<_, _> = hashes.iter().map(|(id, digest)| (id, digest)).collect();
        for (id, path) in declarations {
            let digest = captured.get(id).ok_or_else(|| {
                io::Error::other(format!(
                    "missing captured {role} digest for declared input {id}"
                ))
            })?;
            let mut input = json!({"role":role,"id":id,"path":path,"blake3":digest});
            if sizes {
                // Read lengths from the same capture as the digest, never from the source path.
                let bytes = match role {
                    "font" => project
                        .render_inputs
                        .font_bytes
                        .get(id)
                        .and_then(|data| u64::try_from(data.len()).ok()),
                    "visual" => project
                        .render_inputs
                        .asset_bytes
                        .get(id)
                        .and_then(|data| u64::try_from(data.len()).ok()),
                    "audio" => project.audio_inputs.snapshot_bytes(id),
                    _ => None,
                }
                .ok_or_else(|| {
                    io::Error::other(format!(
                        "missing captured {role} bytes for declared input {id}"
                    ))
                })?;
                input["bytes"] = json!(bytes);
            }
            inputs.push(input);
        }
    }
    inputs.sort_by(|a, b| {
        (a["role"].as_str(), a["id"].as_str()).cmp(&(b["role"].as_str(), b["id"].as_str()))
    });
    Ok(json!({
        "format_version":1,
        "scope":"declared-font-visual-audio-snapshots",
        "scene":project.scene_path,
        "content_hash":project.content_hash,
        "hash_algorithm":"blake3",
        "inputs":inputs,
        "excluded":["managed-recipe-sources","linked-item-extras","licenses","installed-trusted-code"],
    }))
}

#[cfg(test)]
mod tests {
    use super::report;
    use rve_audio::{AudioFormat, AudioLimits, PcmBlock, WavSink};
    use rve_project::Project;
    use serde_json::json;
    use std::{fs, io::Cursor, path::Path};

    #[test]
    fn sizes_follow_open_snapshot_after_sources_change_or_disappear() {
        // Keep temporary project data on the workspace volume.
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let temp = workspace.join(".tmp");
        fs::create_dir_all(&temp).unwrap();
        let root = temp.join(format!(
            "input-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let font = fs::read(workspace.join("assets/fonts/NotoSans-Regular.ttf")).unwrap();
        let visual = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"></svg>"#;
        let format = AudioFormat {
            sample_rate: 1000,
            channels: 1,
        };
        let limits = AudioLimits::default();
        let mut audio = Cursor::new(Vec::new());
        let mut sink = WavSink::new(&mut audio, format, &limits).unwrap();
        sink.write_block(&PcmBlock::new(0, format, vec![0.0; 1000], &limits).unwrap())
            .unwrap();
        sink.finalize().unwrap();
        let audio = audio.into_inner();
        for (path, bytes) in [
            ("font.ttf", font.as_slice()),
            ("visual.svg", visual.as_slice()),
            ("sound.wav", audio.as_slice()),
        ] {
            fs::write(root.join(path), bytes).unwrap();
        }
        let scene = root.join("scene.json");
        fs::write(&scene, serde_json::to_vec(&json!({
            "schema_version":3,"name":"snapshot","width":32,"height":32,
            "fps":{"numerator":10,"denominator":1},"duration_frames":10,
            "background":[0,0,0,1],"layers":[],
            "fonts":[{"id":"font","path":"font.ttf","family":"Noto Sans"}],
            "assets":[{"id":"visual","path":"visual.svg","kind":"svg"}],
            "audio":{"sample_rate":1000,"channels":1,"assets":[{"id":"audio","path":"sound.wav"}],"tracks":[]}
        })).unwrap()).unwrap();
        let mut project = Project::open(&scene).unwrap();
        let before = report(&project, true).unwrap();
        for (path, bytes) in [
            ("font.ttf", font.as_slice()),
            ("visual.svg", visual.as_slice()),
            ("sound.wav", audio.as_slice()),
        ] {
            let entry = before["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|input| input["path"] == path)
                .unwrap();
            assert_eq!(entry["bytes"], bytes.len());
            assert_eq!(entry["blake3"], blake3::hash(bytes).to_hex().to_string());
            fs::write(root.join(path), b"changed source").unwrap();
        }
        assert_eq!(before, report(&project, true).unwrap());
        for path in ["font.ttf", "visual.svg", "sound.wav"] {
            fs::remove_file(root.join(path)).unwrap();
        }
        assert_eq!(before, report(&project, true).unwrap());
        // A broken internal snapshot must fail explicitly instead of reporting a false size.
        project.render_inputs.asset_bytes.remove("visual");
        assert!(
            report(&project, true)
                .unwrap_err()
                .to_string()
                .contains("missing captured visual bytes for declared input visual")
        );
        assert!(report(&project, false).is_ok());
        drop(project);
        fs::remove_dir_all(root).unwrap();
    }
}
