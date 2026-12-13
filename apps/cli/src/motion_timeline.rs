//! Publish scene-local motion compilation as a version-3 shader timeline.
use crate::{transition_ease::TransitionEase, transition_timeline::parse_shader};
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

pub fn compile(
    input: &Path,
    output: &Path,
    overrides: Option<&Path>,
) -> Result<Value, Box<dyn Error>> {
    let input_root = fs::canonicalize(parent(input))?;
    let output_root = fs::canonicalize(parent(output))?;
    if input_root != output_root {
        return Err(
            "timeline output must share the motion input directory so asset paths remain valid"
                .into(),
        );
    }
    let filename = output
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("timeline output needs a UTF-8 filename")?;
    if !rve_scene::safe_relative_path(filename) || filename.starts_with('.') {
        return Err("timeline output needs a safe non-hidden filename".into());
    }
    let build = rve_motion::compile_timeline_with_variables(input, overrides)?;
    // Validate every transition before publishing any part of the generated project.
    for scene in &build.scenes {
        if let Some(boundary) = &scene.transition {
            parse_shader(&boundary.shader)?;
            TransitionEase::parse(boundary.ease.as_deref().unwrap_or("power2.inOut"))?;
            if let Some(accent) = &boundary.accent {
                rve_render::TransitionColors::from_hex(accent)?;
            }
        }
    }
    let mut destinations = Vec::<(PathBuf, Vec<u8>)>::with_capacity(build.scenes.len());
    let mut entries = Vec::with_capacity(build.scenes.len());
    let mut output_bytes = 0_usize;
    for (index, scene) in build.scenes.iter().enumerate() {
        let name = format!("{filename}.scene-{index:03}.json");
        let path = output_root.join(&name);
        if build
            .reserved_asset_paths
            .iter()
            .any(|asset| Path::new(asset) == Path::new(&name))
        {
            return Err(format!("generated scene conflicts with input asset `{name}`").into());
        }
        let bytes = serde_json::to_vec_pretty(&scene.document)?;
        output_bytes = output_bytes
            .checked_add(bytes.len())
            .ok_or("compiled scene bytes overflow")?;
        if output_bytes > 64 * 1024 * 1024 {
            return Err("compiled scene documents exceed 64 MiB".into());
        }
        let parsed = rve_scene::parse_scene_bytes(&bytes)?;
        parsed
            .validate()
            .map_err(|errors| format!("compiled scene validation failed: {errors:?}"))?;
        let mut entry = json!({"scene":name,"start_frame":scene.source_start_frame,"duration_frames":scene.duration_frames});
        if let Some(boundary) = &scene.transition {
            let mut t = json!({"frames":boundary.frames,"shader":boundary.shader});
            if let Some(ease) = &boundary.ease {
                t["ease"] = json!(ease);
            }
            if let Some(accent) = &boundary.accent {
                t["accent"] = json!(accent);
            }
            entry["transition"] = t;
        }
        entries.push(entry);
        destinations.push((path, bytes));
    }
    let audio_name = if let Some(document) = &build.audio_document {
        let name = format!("{filename}.audio.json");
        if build
            .reserved_asset_paths
            .iter()
            .any(|asset| Path::new(asset) == Path::new(&name))
        {
            return Err(
                format!("generated audio scene conflicts with input asset `{name}`").into(),
            );
        }
        let bytes = serde_json::to_vec_pretty(document)?;
        output_bytes = output_bytes
            .checked_add(bytes.len())
            .ok_or("compiled scene bytes overflow")?;
        if output_bytes > 64 * 1024 * 1024 {
            return Err("compiled scene documents exceed 64 MiB".into());
        }
        let parsed = rve_scene::parse_scene_bytes(&bytes)?;
        parsed
            .validate()
            .map_err(|errors| format!("compiled audio scene validation failed: {errors:?}"))?;
        destinations.push((output_root.join(&name), bytes));
        Some(name)
    } else {
        None
    };
    if build
        .reserved_asset_paths
        .iter()
        .any(|asset| Path::new(asset) == Path::new(filename))
    {
        return Err("timeline output conflicts with a declared input asset".into());
    }
    let manifest_path = output_root.join(filename);
    // Never replace an existing file, including a dangling symbolic link.
    for path in destinations
        .iter()
        .map(|(p, _)| p)
        .chain(std::iter::once(&manifest_path))
    {
        match fs::symlink_metadata(path) {
            Ok(_) => return Err(format!("output already exists: {}", path.display()).into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    // Missing or escaping assets are errors before any output is published.
    for asset in &build.reserved_asset_paths {
        if !rve_scene::safe_relative_path(asset) {
            return Err(format!("unsafe asset path `{asset}`").into());
        }
        let path = fs::canonicalize(input_root.join(asset))?;
        if !path.starts_with(&input_root) || !path.is_file() {
            return Err(format!("asset `{asset}` is outside the project or not a file").into());
        }
    }
    let duration = timeline_duration(&build)?;
    let mut manifest = json!({"version":3,"scenes":entries});
    if let Some(name) = &audio_name {
        manifest["audio_scene"] = json!(name);
    }
    if let Some(path) = &build.analysis_source {
        manifest["analysis_source"] = json!(path);
    }
    let manifest = serde_json::to_vec_pretty(&manifest)?;
    let mut written = Vec::new();
    for (path, bytes) in &destinations {
        if let Err(error) = rve_project::atomic_write_new(path, bytes) {
            return Err(format!(
                "scene publication failed after {} files; no timeline was published: {error}",
                written.len()
            )
            .into());
        }
        written.push(path.clone());
    }
    if let Err(error) = rve_project::atomic_write_new(&manifest_path, &manifest) {
        return Err(format!(
            "timeline publication failed after {} scene files: {error}",
            written.len()
        )
        .into());
    }
    let mut result = json!({"timeline":manifest_path,"scenes":&written[..build.scenes.len()],"duration_frames":duration});
    if let Some(name) = &audio_name {
        result["audio_scene"] = json!(output_root.join(name));
    }
    Ok(result)
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn timeline_duration(build: &rve_motion::TimelineBuild) -> Result<u64, Box<dyn Error>> {
    let mut end = 0_u64;
    for scene in &build.scenes {
        let overlap = scene
            .transition
            .as_ref()
            .map_or(0, |transition| u64::from(transition.frames));
        end = end
            .checked_sub(overlap)
            .and_then(|n| n.checked_add(u64::from(scene.duration_frames)))
            .ok_or("timeline duration overflow")?;
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_rig_uses_global_source_windows() {
        // Unique output paths preserve other tests and existing project files.
        let directory = std::env::temp_dir().join(format!(
            "motion-timeline-manifest-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let font =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/NotoSans-Regular.ttf");
        fs::copy(font, directory.join("font.ttf")).unwrap();
        let input = json!({
            "format_version":1, "name":"rig window", "width":160, "height":90,
            "fps":{"numerator":30,"denominator":1}, "background":"#000000",
            "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#777777"},
            "font":{"path":"font.ttf","family":"Noto Sans"},
            "rig":{
                "bones":[{"id":"body"}],
                "poses":[{"id":"a"},{"id":"b","bones":[{"bone":"body","delta":{"x":20}}]}],
                "playback":{"poses":[{"frame":0,"value":"a"},{"frame":17,"value":"b"}]}
            },
            "scenes":[
                {"id":"first","duration_frames":10,"elements":[
                    {"id":"first-dot","kind":"circle","x":30,"y":30,"radius":5,"color":"accent","rig_attachment":{"bone":"body"}}]},
                {"id":"second","duration_frames":10,"transition_frames":2,"elements":[
                    {"id":"second-dot","kind":"circle","x":30,"y":30,"radius":5,"color":"accent","rig_attachment":{"bone":"body"}}]}
            ]
        });
        let path = directory.join("motion.json");
        let output = directory.join("timeline.json");
        fs::write(&path, serde_json::to_vec(&input).unwrap()).unwrap();
        compile(&path, &output, None).unwrap();
        let timeline: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
        assert_eq!(timeline["scenes"][0]["start_frame"], 0);
        assert_eq!(timeline["scenes"][1]["start_frame"], 8);
        assert_eq!(timeline["scenes"][1]["duration_frames"], 10);
        let generated: Value = serde_json::from_slice(
            &fs::read(directory.join("timeline.json.scene-001.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(generated["duration_frames"], 18);
    }
}
