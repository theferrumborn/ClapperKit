//! Route legacy and multi-scene timeline versions to the same exporter.
use crate::{transition_multiscene::MultiTimeline, transition_timeline::Timeline};
use rve_media::{FrameSource, FrameSourceStats, MediaError, PcmAudio};
use rve_render::{Backend, Frame};
use serde::Deserialize;
use std::{error::Error, fs::File, io::Read, path::Path, sync::atomic::AtomicBool};

#[derive(Deserialize)]
struct Header {
    version: u32,
}

pub enum TransitionJob {
    // Both captured timelines are large; keep job routing small without moving their state.
    Legacy(Box<Timeline>),
    Multi(Box<MultiTimeline>),
}

impl TransitionJob {
    pub fn open(path: &Path, backend: Backend) -> Result<Self, Box<dyn Error>> {
        // The bounded version probe selects a strict version-specific parser; neither writes output.
        let mut bytes = Vec::new();
        File::open(path)?.take(1_048_577).read_to_end(&mut bytes)?;
        if bytes.len() > 1_048_576 {
            return Err("transition timeline exceeds 1 MiB".into());
        }
        let header: Header = serde_json::from_slice(&bytes)?;
        match header.version {
            1 | 2 => Ok(Self::Legacy(Box::new(Timeline::open(path, backend)?))),
            3 | 4 => Ok(Self::Multi(Box::new(MultiTimeline::open(path, backend)?))),
            _ => Err("unsupported transition timeline version".into()),
        }
    }
    /// Validate GPU text admission for every source interval used in export.
    pub fn preflight_text(&self, backend: Backend) -> Result<(), Box<dyn Error>> {
        match self {
            Self::Legacy(t) => t.preflight_text(backend),
            Self::Multi(t) => t.preflight_text(),
        }
    }

    pub fn output_scene(&self) -> rve_scene::Scene {
        match self {
            Self::Legacy(t) => t.output_scene(),
            Self::Multi(t) => t.output_scene(),
        }
    }
    pub fn check_output(&self, path: &Path) -> Result<(), Box<dyn Error>> {
        match self {
            Self::Legacy(t) => t.check_output(path),
            Self::Multi(t) => t.check_output(path),
        }
    }
    pub fn mixed_audio(&self, cancel: &AtomicBool) -> Result<Option<PcmAudio>, Box<dyn Error>> {
        match self {
            Self::Legacy(t) => t.mixed_audio(cancel),
            Self::Multi(t) => t.mixed_audio(cancel),
        }
    }
    pub fn shader_name(&self) -> Option<&'static str> {
        match self {
            Self::Legacy(t) => Some(t.shader_name()),
            Self::Multi(_) => None,
        }
    }
    pub fn transitions(&self) -> Option<Vec<serde_json::Value>> {
        match self {
            Self::Legacy(_) => None,
            Self::Multi(t) => Some(t.transitions()),
        }
    }
}

impl FrameSource for TransitionJob {
    fn frame(&mut self, scene: &rve_scene::Scene, index: u64) -> Result<Frame, MediaError> {
        match self {
            Self::Legacy(t) => t.frame(scene, index),
            Self::Multi(t) => t.frame(scene, index),
        }
    }
    fn source_stats(&self) -> FrameSourceStats {
        match self {
            Self::Legacy(t) => t.source_stats(),
            Self::Multi(t) => t.source_stats(),
        }
    }
}
