// Keep all UHD probes on the same bounded source and camera sample.
pub fn prepare(
    path: impl AsRef<std::path::Path>,
    label: &str,
) -> Result<rve_render::scene3d::prepare::PreparedScene3d, Box<dyn std::error::Error>> {
    use rve_render::scene3d::prepare::{PreparationBudget3d, PreparedScene3d};
    use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
    use std::fs::File;
    // Bound fixture ingestion before invoking the canonical scene validator.
    let bytes = read_bounded(File::open(path)?, 16 * 1024 * 1024)?;
    let scene = rve_scene::parse_scene_bytes(&bytes)?;
    let native = scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::Scene3d { scene } => Some(scene),
            _ => None,
        })
        .ok_or("missing 3D layer")?;
    let state = sample_scene3d(
        native,
        FrameSample::integer(0),
        scene.duration_frames,
        &SourceLimits3d::default(),
        label,
    )?;
    let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
    let [width, height] = prepared.size();
    if [width, height] != [3840, 2160] {
        return Err("expected the UHD research fixture".into());
    }
    Ok(prepared)
}

// Read one extra byte so valid JSON followed by a long tail cannot be truncated silently.
fn read_bounded(input: impl std::io::Read, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "research fixture too large",
        ));
    }
    Ok(bytes)
}

#[test]
fn bounded_reader_distinguishes_exact_eof_from_a_truncated_prefix() {
    for limit in [1usize, 2, 63, 64, 65, 4096] {
        for size in [limit - 1, limit, limit + 1, limit * 2] {
            let data = vec![b' '; size];
            let mut input = data.as_slice();
            let result = read_bounded(&mut input, limit as u64);
            assert_eq!(input.len(), size.saturating_sub(limit + 1));
            if size <= limit {
                assert_eq!(result.unwrap(), data);
            } else {
                assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
            }
        }
    }
}
