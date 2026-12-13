//! Miracle Native: deterministic layer decomposition and local post-production
//! for scenes authored in the Rust Video Engine.
//!
//! The engine already owns every layer, mask, camera and depth value. Miracle
//! Native does not estimate them from pixels: it evaluates the scene graph,
//! extracts each authoured layer through the renderer, and publishes a
//! verifiable bundle that an agent or the Studio can inspect and edit.

mod analysis;
mod bundle;
mod edits;
mod manifest;

pub use analysis::{MiracleAnalysis, MiracleOccurrence, analyze};
pub use bundle::{
    MiracleBundle, MiracleBundleReport, MiracleFrame, MiracleLimits, MiracleOptions, decompose,
    decompose_cancellable, write_bundle,
};
pub use edits::{MiracleEdit, MiracleEditPlan, apply_edits, layer_content_kind, layer_transform};
pub use manifest::LayerPath;
pub use manifest::{
    MIRACLE_SCHEMA_VERSION, MiracleBounds, MiracleDepthInfo, MiracleLayer, MiracleManifest,
    MiracleSource, MiracleWorld,
};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MiracleError {
    #[error("miracle operation cancelled")]
    Cancelled,
    #[error("miracle layer path does not exist: {0}")]
    LayerNotFound(String),
    #[error("miracle layer {0} has no camera in its owning visual")]
    LayerHasNoCamera(String),
    #[error("miracle frame {frame} is outside scene duration {duration}")]
    FrameOutsideScene { frame: u64, duration: u64 },
    #[error("miracle layer limit {limit} exceeded")]
    LayerLimit { limit: usize },
    #[error("miracle output already exists: {}", .0.display())]
    OutputExists(std::path::PathBuf),
    #[error("miracle output path is not an empty directory: {}", .0.display())]
    OutputNotEmpty(std::path::PathBuf),
    #[error("miracle bundle path escapes its root: {}", .0.display())]
    PathEscape(std::path::PathBuf),
    #[error("scene: {0}")]
    Scene(String),
    #[error("project: {0}")]
    Project(#[from] rve_project::ProjectError),
    #[error("render: {0}")]
    Render(#[from] rve_render::RenderError),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("filesystem: {0}")]
    Io(#[from] std::io::Error),
    #[error("PNG: {0}")]
    Png(#[from] png::EncodingError),
}
