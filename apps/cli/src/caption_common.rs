use rve_project::{
    Project,
    scene_edit::{EditOperation, EditRequest, MAX_EDIT_OPERATIONS, apply_edit_operations},
};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn parse_color(value: &str) -> Result<[f32; 4], Box<dyn Error>> {
    let value = value.strip_prefix('#').unwrap_or(value);
    if !matches!(value.len(), 6 | 8) || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("fill must be #RRGGBB or #RRGGBBAA".into());
    }
    let mut color = [1.0; 4];
    for (index, channel) in value.as_bytes().chunks_exact(2).enumerate() {
        color[index] = f32::from(u8::from_str_radix(std::str::from_utf8(channel)?, 16)?) / 255.0;
    }
    Ok(color)
}

pub(crate) fn output_path(project: &Project, output: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if fs::canonicalize(parent)? != project.root {
        return Err("output must be in the source project directory".into());
    }
    Ok(project
        .root
        .join(output.file_name().ok_or("output requires a filename")?))
}

pub(crate) fn publish(
    project: &Project,
    output: &Path,
    operations: &[EditOperation],
) -> Result<String, Box<dyn Error>> {
    // Edits remain private until every chunk validates and the fresh file is published.
    let mut candidate = project.scene.clone();
    for batch in operations.chunks(MAX_EDIT_OPERATIONS) {
        candidate = apply_edit_operations(
            &candidate,
            &EditRequest {
                version: 1,
                operations: batch.to_vec(),
            },
        )?;
    }
    rve_project::validate_inputs(&candidate, &project.root)?;
    let bytes = serde_json::to_vec_pretty(&candidate)?;
    if rve_scene::parse_scene_bytes(&bytes)? != candidate {
        return Err("caption edit did not survive scene serialization".into());
    }
    rve_project::atomic_write_new(output, &bytes)?;
    Ok(Project::open(output)?.content_hash)
}
