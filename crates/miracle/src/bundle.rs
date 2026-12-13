use crate::MiracleError;
use crate::analysis::{MiracleOccurrence, analyze, isolate_layer};
use crate::manifest::{LayerPath, MiracleBounds, MiracleDepthInfo, MiracleLayer, MiracleManifest};
use rve_project::Project;
use rve_render::{Backend, Frame, Renderer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct MiracleLimits {
    pub max_layers: usize,
    pub max_pixels: u64,
    /// Alpha values below this threshold count as empty for bounds, coverage,
    /// depth and picking. The rendered PNG remains untouched.
    pub alpha_threshold: u8,
}

impl Default for MiracleLimits {
    fn default() -> Self {
        Self {
            max_layers: 256,
            max_pixels: 33_554_432,
            alpha_threshold: 8,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MiracleOptions {
    pub backend: Backend,
    pub limits: MiracleLimits,
}

impl Default for MiracleOptions {
    fn default() -> Self {
        Self {
            backend: Backend::Cpu,
            limits: MiracleLimits::default(),
        }
    }
}

#[derive(Debug)]
pub struct LayerCapture {
    pub path: LayerPath,
    pub frame: Frame,
    pub bounds: Option<MiracleBounds>,
    pub coverage: f32,
}

#[derive(Debug)]
pub struct MiracleFrame {
    pub manifest: MiracleManifest,
    pub composite: Frame,
    /// Raw world-z layer-plane depth per pixel. Background pixels use `far`.
    pub depth: Vec<f32>,
    pub near: f64,
    pub far: f64,
    pub captures: Vec<LayerCapture>,
    pub occurrences: Vec<MiracleOccurrence>,
    pub backend: Backend,
    alpha_threshold: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleBundleReport {
    pub output: String,
    pub manifest: String,
    pub composite: String,
    pub depth: String,
    pub layers: Vec<String>,
    pub frame: u64,
    pub width: u32,
    pub height: u32,
    pub layer_count: usize,
    pub active_layer_count: usize,
    pub captured_layers: usize,
    pub near: f64,
    pub far: f64,
    pub backend: String,
}

impl MiracleFrame {
    /// Pick the topmost visible authoured layer at a composite pixel. This is
    /// exact for the authored layer coverage, not a model prediction.
    pub fn pick(&self, x: u32, y: u32) -> Option<&MiracleLayer> {
        if x >= self.composite.width || y >= self.composite.height {
            return None;
        }
        let mut by_path = BTreeMap::new();
        for capture in &self.captures {
            by_path.insert(capture.path.clone(), capture);
        }
        for occurrence in self.occurrences.iter().rev() {
            let Some(capture) = by_path.get(&occurrence.layer_path) else {
                continue;
            };
            let width = capture.frame.width as usize;
            let offset = (y as usize * width + x as usize) * 4;
            let alpha = capture.frame.rgba.get(offset + 3).copied().unwrap_or(0);
            if alpha >= self.alpha_threshold {
                return self.manifest.find(&occurrence.layer_path);
            }
        }
        None
    }

    pub fn width(&self) -> u32 {
        self.composite.width
    }

    pub fn height(&self) -> u32 {
        self.composite.height
    }

    pub fn bundle_report(&self, bundle: &MiracleBundle) -> MiracleBundleReport {
        MiracleBundleReport {
            output: bundle.root.display().to_string(),
            manifest: bundle.manifest_path.display().to_string(),
            composite: bundle.composite_path.display().to_string(),
            depth: bundle.depth_path.display().to_string(),
            layers: bundle
                .layer_paths
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            frame: self.manifest.frame,
            width: self.width(),
            height: self.height(),
            layer_count: self.manifest.layers.len(),
            active_layer_count: self
                .manifest
                .layers
                .iter()
                .filter(|layer| layer.active_at_frame)
                .count(),
            captured_layers: self.captures.len(),
            near: self.near,
            far: self.far,
            backend: format!("{:?}", self.backend).to_lowercase(),
        }
    }
}

#[derive(Debug)]
pub struct MiracleBundle {
    pub root: PathBuf,
    pub manifest_path: PathBuf,
    pub composite_path: PathBuf,
    pub depth_path: PathBuf,
    pub layer_paths: Vec<PathBuf>,
}

pub fn decompose(
    project: &Project,
    frame: u64,
    options: &MiracleOptions,
) -> Result<MiracleFrame, MiracleError> {
    decompose_cancellable(project, frame, options, || false)
}

pub fn decompose_cancellable(
    project: &Project,
    frame: u64,
    options: &MiracleOptions,
    cancelled: impl Fn() -> bool,
) -> Result<MiracleFrame, MiracleError> {
    if cancelled() {
        return Err(MiracleError::Cancelled);
    }
    let analysis = analyze(project, frame)?;
    let limits = &options.limits;
    if analysis.manifest.layers.len() > limits.max_layers {
        return Err(MiracleError::LayerLimit {
            limit: limits.max_layers,
        });
    }
    let pixels = u64::from(analysis.manifest.width)
        .checked_mul(u64::from(analysis.manifest.height))
        .ok_or_else(|| MiracleError::Scene("frame pixel count overflow".into()))?;
    if pixels > limits.max_pixels {
        return Err(MiracleError::Scene(format!(
            "frame has {pixels} pixels, limit {}",
            limits.max_pixels
        )));
    }

    let mut renderer = Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        options.backend,
    )?;
    if cancelled() {
        return Err(MiracleError::Cancelled);
    }
    let composite = renderer.render(&project.scene, frame)?;
    if cancelled() {
        return Err(MiracleError::Cancelled);
    }

    let mut manifest = analysis.manifest;
    let mut captures: Vec<LayerCapture> = Vec::new();
    let mut capture_by_path: BTreeMap<LayerPath, usize> = BTreeMap::new();
    for index in 0..manifest.layers.len() {
        if cancelled() {
            return Err(MiracleError::Cancelled);
        }
        if !manifest.layers[index].active_at_frame {
            continue;
        }
        let path = LayerPath {
            scope: manifest.layers[index].scope.clone(),
            index: manifest.layers[index].index,
        };
        let mut isolated = project.scene.clone();
        if !isolate_layer(&mut isolated, &path) {
            continue;
        }
        let rendered = renderer.render(&isolated, frame)?;
        if cancelled() {
            return Err(MiracleError::Cancelled);
        }
        let Some((bounds, coverage)) = alpha_stats(&rendered, limits.alpha_threshold)? else {
            continue;
        };
        let capture_index = captures.len();
        let slug = capture_slug(&manifest.layers[index].id);
        let alpha_path = format!("layers/{capture_index:03}-{slug}.png");
        manifest.layers[index].capture_index = Some(capture_index);
        manifest.layers[index].bounds = Some(bounds.clone());
        manifest.layers[index].coverage = coverage;
        manifest.layers[index].alpha_path = Some(alpha_path);
        capture_by_path.insert(path.clone(), capture_index);
        captures.push(LayerCapture {
            path,
            frame: rendered,
            bounds: Some(bounds),
            coverage,
        });
    }
    if cancelled() {
        return Err(MiracleError::Cancelled);
    }

    let (near, far) = depth_bounds(&analysis.occurrences);
    let depth = composite_depth(
        composite.width,
        composite.height,
        &analysis.occurrences,
        &captures,
        &capture_by_path,
        limits.alpha_threshold,
    );
    manifest.composite = Some("composite.png".to_owned());
    manifest.depth = Some(MiracleDepthInfo {
        path: "depth.png".to_owned(),
        encoding: "gray16be: near=65535, far=4096, background=0".to_owned(),
        near,
        far,
        background: far,
    });

    Ok(MiracleFrame {
        manifest,
        composite,
        depth,
        near,
        far,
        captures,
        occurrences: analysis.occurrences,
        backend: options.backend,
        alpha_threshold: limits.alpha_threshold,
    })
}

pub fn write_bundle(
    frame: &MiracleFrame,
    output: &Path,
    force: bool,
) -> Result<MiracleBundle, MiracleError> {
    if output.exists() {
        if !force {
            return Err(MiracleError::OutputExists(output.to_path_buf()));
        }
        if !output.is_dir() {
            return Err(MiracleError::OutputNotEmpty(output.to_path_buf()));
        }
        fs::remove_dir_all(output)?;
    }
    fs::create_dir_all(output)?;
    let layers_dir = output.join("layers");
    fs::create_dir_all(&layers_dir)?;

    let composite_path = output.join("composite.png");
    write_rgba_png(&composite_path, &frame.composite)?;
    let depth_path = output.join("depth.png");
    write_depth_png(
        &depth_path,
        frame.width(),
        frame.height(),
        frame.near,
        frame.far,
        &frame.depth,
    )?;

    let mut layer_paths = Vec::with_capacity(frame.captures.len());
    for capture in &frame.captures {
        let Some(index) = frame.manifest.layers.iter().position(|layer| {
            layer.scope.as_deref() == capture.path.scope.as_deref()
                && layer.index == capture.path.index
        }) else {
            return Err(MiracleError::LayerNotFound(capture.path.path()));
        };
        let relative = frame.manifest.layers[index]
            .alpha_path
            .clone()
            .ok_or_else(|| MiracleError::LayerNotFound(capture.path.path()))?;
        let path = safe_join(output, &relative)?;
        write_rgba_png(&path, &capture.frame)?;
        layer_paths.push(path);
    }

    let manifest_path = output.join("manifest.json");
    let manifest_json = serde_json::to_vec_pretty(&frame.manifest)?;
    let mut writer = BufWriter::new(File::create(&manifest_path)?);
    writer.write_all(&manifest_json)?;
    writer.write_all(b"\n")?;
    writer.flush()?;

    Ok(MiracleBundle {
        root: output.to_path_buf(),
        manifest_path,
        composite_path,
        depth_path,
        layer_paths,
    })
}

impl MiracleFrame {}

fn alpha_stats(frame: &Frame, threshold: u8) -> Result<Option<(MiracleBounds, f32)>, MiracleError> {
    if frame.rgba.len() != frame.width as usize * frame.height as usize * 4 {
        return Err(MiracleError::Scene(
            "renderer returned a malformed RGBA frame".into(),
        ));
    }
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0_u32;
    let mut max_y = 0_u32;
    let mut count = 0_u64;
    for y in 0..frame.height {
        for x in 0..frame.width {
            let offset = (y as usize * frame.width as usize + x as usize) * 4;
            if frame.rgba[offset + 3] >= threshold {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                count += 1;
            }
        }
    }
    if count == 0 {
        return Ok(None);
    }
    let bounds = MiracleBounds {
        x: min_x,
        y: min_y,
        width: max_x - min_x + 1,
        height: max_y - min_y + 1,
    };
    let total = u64::from(frame.width) * u64::from(frame.height);
    let coverage = count as f32 / total.max(1) as f32;
    Ok(Some((bounds, coverage)))
}

fn depth_bounds(occurrences: &[MiracleOccurrence]) -> (f64, f64) {
    if occurrences.is_empty() {
        return (0.0, 1.0);
    }
    let mut near = f64::INFINITY;
    let mut far = f64::NEG_INFINITY;
    for occurrence in occurrences {
        near = near.min(occurrence.depth);
        far = far.max(occurrence.depth);
    }
    if !near.is_finite() || !far.is_finite() || (far - near).abs() < 1e-9 {
        (near, near + 1.0)
    } else {
        (near, far)
    }
}

fn composite_depth(
    width: u32,
    height: u32,
    occurrences: &[MiracleOccurrence],
    captures: &[LayerCapture],
    capture_by_path: &BTreeMap<LayerPath, usize>,
    threshold: u8,
) -> Vec<f32> {
    // NaN marks uncovered pixels so the PNG can reserve code 0 for "no layer".
    let mut depth = vec![f32::NAN; width as usize * height as usize];
    for occurrence in occurrences {
        let Some(capture_index) = capture_by_path.get(&occurrence.layer_path) else {
            continue;
        };
        let capture = &captures[*capture_index];
        for y in 0..height.min(capture.frame.height) {
            for x in 0..width.min(capture.frame.width) {
                let source = (y as usize * capture.frame.width as usize + x as usize) * 4;
                if capture.frame.rgba[source + 3] >= threshold {
                    depth[y as usize * width as usize + x as usize] = occurrence.depth as f32;
                }
            }
        }
    }
    depth
}

fn write_rgba_png(path: &Path, frame: &Frame) -> Result<(), MiracleError> {
    let file = File::create(path)?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&frame.rgba)?;
    writer.finish()?;
    Ok(())
}

fn write_depth_png(
    path: &Path,
    width: u32,
    height: u32,
    near: f64,
    far: f64,
    depth: &[f32],
) -> Result<(), MiracleError> {
    let range = (far - near).abs().max(1e-9);
    let mut bytes = Vec::with_capacity(depth.len() * 2);
    for value in depth {
        if !value.is_finite() {
            bytes.extend_from_slice(&0_u16.to_be_bytes());
            continue;
        }
        // Reserve 0 for uncovered background. The far plane starts at 4096/65535
        // so it remains visible in a standard depth preview without losing the
        // near/far ordering.
        let normalized = ((far - f64::from(*value)) / range).clamp(0.0, 1.0);
        let encoded = 4096 + (normalized * 61_439.0).round() as u16;
        bytes.extend_from_slice(&encoded.to_be_bytes());
    }
    let file = File::create(path)?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Sixteen);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&bytes)?;
    writer.finish()?;
    Ok(())
}

fn capture_slug(id: &str) -> String {
    let mut slug = String::with_capacity(id.len().min(64));
    for character in id.chars() {
        if slug.len() >= 64 {
            break;
        }
        if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
            slug.push(character.to_ascii_lowercase());
        } else {
            slug.push('-');
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "layer".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn safe_join(root: &Path, relative: &str) -> Result<PathBuf, MiracleError> {
    let relative_path = Path::new(relative);
    if relative_path.is_absolute()
        || relative_path.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(MiracleError::PathEscape(relative_path.to_path_buf()));
    }
    let candidate = root.join(relative_path);
    if candidate.starts_with(root) {
        Ok(candidate)
    } else {
        Err(MiracleError::PathEscape(candidate))
    }
}
