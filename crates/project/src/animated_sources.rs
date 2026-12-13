//! Admit native animated clip sources against one project's captured bytes and budgets.
use crate::{ProjectError, animated_clip};
use rve_render::{ClipFrameMemoryBudget, RendererInputs};
use rve_scene::{AssetKind, Content, FrameRate, ResourceLimits, Scene};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Debug, Clone, serde::Serialize)]
pub struct AnimatedMediaInfo {
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
    pub frames: u64,
}

impl From<&animated_clip::AnimatedSource> for AnimatedMediaInfo {
    fn from(source: &animated_clip::AnimatedSource) -> Self {
        Self {
            width: source.width,
            height: source.height,
            fps: source.fps,
            frames: source.frames,
        }
    }
}

pub fn animated_media_info(
    path: &str,
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<AnimatedMediaInfo, ProjectError> {
    let format = animated_clip::format(path)
        .ok_or_else(|| ProjectError::Invalid(format!("unsupported animated media path: {path}")))?;
    if bytes.len() as u64 > limits.max_asset_bytes.min(limits.max_total_asset_bytes) {
        return Err(ProjectError::Invalid(
            "animated asset exceeds the project input byte limit".into(),
        ));
    }
    let (frames, references) = pools(limits.max_clip_frame_bytes, limits.max_clip_reference_bytes);
    let source = match format {
        animated_clip::AnimatedFormat::Lottie => {
            animated_clip::open_lottie(bytes, frames, references)
        }
        animated_clip::AnimatedFormat::PngSequence => {
            super::png_sequence::open_source(Arc::from(bytes), frames, references, &mut || false)
        }
        animated_clip::AnimatedFormat::Gif => animated_clip::open_gif(bytes, frames.limit_bytes()),
    }
    .map_err(|message| ProjectError::Invalid(format!("animated asset {path}: {message}")))?;
    Ok((&source).into())
}

pub(crate) type CapturedMedia = BTreeMap<String, AnimatedMediaInfo>;

pub(crate) fn validate_ranges(scene: &Scene, media: &CapturedMedia) -> Result<(), ProjectError> {
    // Crossing the version boundary can select a different adapter for the same captured path.
    if scene
        .assets
        .iter()
        .any(|asset| format(scene, asset).is_some() != media.contains_key(&asset.id))
    {
        return Err(ProjectError::Invalid(
            "edited clip format declarations require saving and reopening the project".into(),
        ));
    }
    if media.is_empty() {
        return Ok(());
    }
    if scene.schema_version < 34 {
        return Err(ProjectError::Invalid(
            "native animated clip sources require Scene34".into(),
        ));
    }
    for layer in scene
        .layers
        .iter()
        .chain(scene.compositions.iter().flat_map(|def| &def.layers))
    {
        if let Content::VideoClip {
            asset,
            source_fps,
            source_start_frame,
            source_frames,
            ..
        } = &layer.content
            && let Some(source) = media.get(asset)
        {
            // Store the file's intrinsic clock in the layer. Playback rate belongs to clip_clock.
            if u64::from(source_fps.numerator) * u64::from(source.fps.denominator)
                != u64::from(source.fps.numerator) * u64::from(source_fps.denominator)
                || source_start_frame
                    .checked_add(*source_frames)
                    .is_none_or(|end| end > source.frames)
            {
                return Err(ProjectError::Invalid(format!(
                    "animated layer {} declares a clock or frame range outside {asset}",
                    layer.id
                )));
            }
        }
    }
    Ok(())
}

// Older scene versions retain AV1 dispatch, including files with arbitrary suffixes.
pub(crate) fn format(
    scene: &Scene,
    asset: &rve_scene::Asset,
) -> Option<animated_clip::AnimatedFormat> {
    if scene.schema_version >= 34 && asset.kind == AssetKind::Clip {
        animated_clip::format(&asset.path)
    } else {
        None
    }
}

pub(crate) fn pools(
    frame_bytes: u64,
    reference_bytes: u64,
) -> (ClipFrameMemoryBudget, ClipFrameMemoryBudget) {
    (
        ClipFrameMemoryBudget::new(frame_bytes.min(128 * 1024 * 1024)),
        ClipFrameMemoryBudget::new(reference_bytes.min(256 * 1024 * 1024)),
    )
}

pub(crate) struct Admission {
    pub media: CapturedMedia,
    #[cfg(feature = "clip-decode")]
    pub frames: ClipFrameMemoryBudget,
    #[cfg(feature = "clip-decode")]
    pub references: ClipFrameMemoryBudget,
}

pub(crate) fn install(
    scene: &Scene,
    inputs: &mut RendererInputs,
    limits: &ResourceLimits,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Admission, ProjectError> {
    let mut remaining = limits.max_clip_frame_bytes;
    let mut media = CapturedMedia::new();
    let mut sampled = Vec::new();
    for asset in &scene.assets {
        let Some(format) = format(scene, asset) else {
            continue;
        };
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let bytes = inputs.asset_bytes.get(&asset.id).ok_or_else(|| {
            ProjectError::Invalid(format!("missing captured animated asset {}", asset.id))
        })?;
        if !matches!(format, animated_clip::AnimatedFormat::Gif) {
            sampled.push((asset, bytes, format));
            continue;
        }
        let source = animated_clip::open_gif(bytes, remaining).map_err(|message| {
            ProjectError::Invalid(format!("animated asset {}: {message}", asset.path))
        })?;
        remaining = remaining
            .checked_sub(source.provider.resident_bytes())
            .ok_or_else(|| {
                ProjectError::Invalid("animated clips exceed the shared frame budget".into())
            })?;
        media.insert(asset.id.clone(), (&source).into());
        inputs
            .clip_providers
            .insert(asset.id.clone(), source.provider);
    }
    // Static rasters consume their retained bytes first. Dynamic sources share the actual pools.
    let (frames, references) = pools(remaining, limits.max_clip_reference_bytes);
    for (asset, bytes, format) in sampled {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let result = if matches!(format, animated_clip::AnimatedFormat::PngSequence) {
            super::png_sequence::open_source(
                Arc::clone(bytes),
                frames.clone(),
                references.clone(),
                cancelled,
            )
        } else {
            animated_clip::open_lottie(bytes, frames.clone(), references.clone())
        };
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let source = result.map_err(|message| {
            ProjectError::Invalid(format!("animated asset {}: {message}", asset.path))
        })?;
        media.insert(asset.id.clone(), (&source).into());
        inputs
            .clip_providers
            .insert(asset.id.clone(), source.provider);
    }
    validate_ranges(scene, &media)?;
    Ok(Admission {
        media,
        #[cfg(feature = "clip-decode")]
        frames,
        #[cfg(feature = "clip-decode")]
        references,
    })
}
