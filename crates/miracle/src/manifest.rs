use rve_core::FrameRate;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MIRACLE_SCHEMA_VERSION: u32 = 1;

/// Stable address of an authored layer. `scope` is `None` for root layers and
/// `Some(composition_id)` for layers inside a reusable composition.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct LayerPath {
    pub scope: Option<String>,
    pub index: usize,
}

impl LayerPath {
    pub fn root(index: usize) -> Self {
        Self { scope: None, index }
    }

    pub fn composition(scope: impl Into<String>, index: usize) -> Self {
        Self {
            scope: Some(scope.into()),
            index,
        }
    }

    pub fn path(&self) -> String {
        match &self.scope {
            Some(scope) => format!("compositions/{scope}/layers/{}", self.index),
            None => format!("root/layers/{}", self.index),
        }
    }

    pub fn selector(&self) -> String {
        match &self.scope {
            Some(scope) => format!("{scope}[{}]", self.index),
            None => format!("root[{}]", self.index),
        }
    }

    pub fn label(&self) -> String {
        match &self.scope {
            Some(scope) => format!("{scope} / layer {}", self.index + 1),
            None => format!("root / layer {}", self.index + 1),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleSource {
    pub scene_path: String,
    pub scene_name: String,
    pub content_hash: String,
    pub schema_version: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleBounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleDepthInfo {
    pub path: String,
    /// `gray16be: near=65535, far=0` is the only currently emitted encoding.
    pub encoding: String,
    pub near: f64,
    pub far: f64,
    pub background: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleLayer {
    pub id: String,
    pub path: String,
    pub scope: Option<String>,
    pub index: usize,
    pub parent_path: Option<String>,
    pub content_kind: String,
    pub label: String,
    pub text: Option<String>,
    pub asset: Option<String>,
    pub composition: Option<String>,
    pub active_at_frame: bool,
    pub depth: Option<f64>,
    pub depth_occurrences: Vec<f64>,
    pub opacity_base: f64,
    pub start_frame: u64,
    pub end_frame: Option<u64>,
    pub capture_index: Option<usize>,
    pub bounds: Option<MiracleBounds>,
    pub coverage: f32,
    pub alpha_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleWorldLabel {
    pub path: String,
    pub label: String,
    pub kind: String,
    pub depth: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleWorld {
    pub scene_name: String,
    pub schema_version: u32,
    pub frame: u64,
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
    pub duration_frames: u64,
    pub layer_count: usize,
    pub active_layer_count: usize,
    pub compositions: Vec<String>,
    pub camera_scopes: Vec<String>,
    pub audio: bool,
    pub texts: Vec<String>,
    pub labels: Vec<MiracleWorldLabel>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MiracleManifest {
    pub schema_version: u32,
    pub source: MiracleSource,
    pub frame: u64,
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
    pub duration_frames: u64,
    pub background: [f32; 4],
    /// Bundle-relative path once a bundle has been written; `None` for analysis.
    pub composite: Option<String>,
    pub depth: Option<MiracleDepthInfo>,
    pub layers: Vec<MiracleLayer>,
    pub world: MiracleWorld,
}

impl MiracleManifest {
    pub fn find(&self, path: &LayerPath) -> Option<&MiracleLayer> {
        self.layers.iter().find(|layer| {
            layer.index == path.index && layer.scope.as_deref() == path.scope.as_deref()
        })
    }

    pub fn find_mut(&mut self, path: &LayerPath) -> Option<&mut MiracleLayer> {
        self.layers.iter_mut().find(|layer| {
            layer.index == path.index && layer.scope.as_deref() == path.scope.as_deref()
        })
    }
}
