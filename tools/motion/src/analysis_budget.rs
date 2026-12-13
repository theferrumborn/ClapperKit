//! Per-operation captured audio and frame-work budget for reactive compilation.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{Fps, reactive_timeline::ReactiveSource};

const MAX_SOURCES: usize = 128;
const MAX_WINDOWS: usize = 4096;
pub(crate) const DEFAULT_ANALYSIS_BYTES: u64 = 256 * 1024 * 1024;

type SourceKey = (PathBuf, String);
type WindowKey = (PathBuf, String, u32, u32, u64, u32);

/// A source identity is informative only; the plan does not embed its media bytes.
pub(crate) struct CapturedAnalysisInput {
    pub root: PathBuf,
    pub relative: String,
    pub bytes: u64,
    pub blake3: String,
}

pub(crate) struct AnalysisBudget {
    max_bytes: u64,
    max_frames: u64,
    // Frame clocks can address very long stretches at low FPS; bound decoded
    // sample processing independently of frame count.
    max_sample_work: u64,
    bytes: u64,
    frames: u64,
    sample_work: u64,
    sources: BTreeMap<SourceKey, ReactiveSource>,
    windows: BTreeMap<WindowKey, Arc<Vec<f64>>>,
    used: BTreeSet<SourceKey>,
}

impl AnalysisBudget {
    pub(crate) fn new(max_bytes: u64, max_frames: u64) -> Self {
        Self {
            max_bytes,
            max_frames,
            max_sample_work: max_bytes.saturating_mul(8),
            bytes: 0,
            frames: 0,
            sample_work: 0,
            sources: BTreeMap::new(),
            windows: BTreeMap::new(),
            used: BTreeSet::new(),
        }
    }

    /// Start tracking the inputs used by the next independent compilation.
    pub(crate) fn clear_usage(&mut self) {
        self.used.clear();
    }

    pub(crate) fn used_inputs(&self) -> Vec<CapturedAnalysisInput> {
        self.used
            .iter()
            .filter_map(|(root, relative)| {
                let source = self.sources.get(&(root.clone(), relative.clone()))?;
                Some(CapturedAnalysisInput {
                    root: root.clone(),
                    relative: relative.clone(),
                    bytes: source.captured_bytes(),
                    blake3: source.captured_hash().to_owned(),
                })
            })
            .collect()
    }

    /// Capture each rooted WAV once and share identical frame-clock windows.
    pub(crate) fn window(
        &mut self,
        root: &Path,
        relative: &str,
        fps: Fps,
        start: u64,
        duration: u32,
    ) -> Result<Arc<Vec<f64>>, String> {
        if fps.numerator == 0 || fps.denominator == 0 {
            return Err("analysis frame rate must be positive".into());
        }
        if !rve_scene::safe_relative_path(relative) {
            return Err("analysis audio must use a safe relative path".into());
        }
        start
            .checked_add(u64::from(duration))
            .ok_or("reactive frame overflow")?;
        if duration == 0 {
            return Ok(Arc::new(Vec::new()));
        }
        let root = root
            .canonicalize()
            .map_err(|error| format!("analysis root: {error}"))?;
        let source_key = (root.clone(), relative.to_owned());
        let window_key = (
            root.clone(),
            relative.to_owned(),
            fps.numerator,
            fps.denominator,
            start,
            duration,
        );
        if let Some(window) = self.windows.get(&window_key) {
            self.used.insert(source_key);
            return Ok(window.clone());
        }
        if self.windows.len() >= MAX_WINDOWS {
            return Err("analysis window count limit exceeded".into());
        }
        let next_frames = self
            .frames
            .checked_add(u64::from(duration))
            .ok_or("analysis frame work overflow")?;
        if next_frames > self.max_frames {
            return Err("analysis frame work budget exceeded".into());
        }
        if !self.sources.contains_key(&source_key) {
            if self.sources.len() >= MAX_SOURCES {
                return Err("analysis source count limit exceeded".into());
            }
            let remaining = self
                .max_bytes
                .checked_sub(self.bytes)
                .ok_or("analysis input budget overflow")?;
            // The descriptor-backed reader refuses an oversized source before copying it.
            let source = ReactiveSource::open_with_byte_limit(&root, relative, remaining)?;
            self.bytes = self
                .bytes
                .checked_add(source.captured_bytes())
                .ok_or("analysis input byte overflow")?;
            if self.bytes > self.max_bytes {
                return Err("analysis input byte budget exceeded".into());
            }
            self.sources.insert(source_key.clone(), source);
        }
        let source = self
            .sources
            .get_mut(&source_key)
            .ok_or("analysis source disappeared")?;
        let sample_work = source.work_samples(fps, start, duration)?;
        let next_work = self
            .sample_work
            .checked_add(sample_work)
            .ok_or("analysis sample work overflow")?;
        if next_work > self.max_sample_work {
            return Err("analysis sample work budget exceeded".into());
        }
        // Charge before seeking and decoding the captured payload.
        self.frames = next_frames;
        self.sample_work = next_work;
        let values = source.window(fps, start, duration)?;
        source.verify_snapshot()?;
        let values = Arc::new(values);
        self.used.insert(source_key);
        self.windows.insert(window_key, values.clone());
        Ok(values)
    }
}
