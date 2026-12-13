//! Versioned authoring input captured independently of expanded scene ownership.
use super::{
    BoilOverlay, LiquidTimingOverlay, LiquidTimingOverlayV2, MAX_SOURCE_BYTES, RecipeDefinition,
    RecipeRequest, RecipeSourceStore, RecipeTimingOverlay,
};
use crate::ProjectError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

/// Compiler1 sources and independently versioned optional overlays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeBuild {
    pub definition: RecipeDefinition,
    pub request: RecipeRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<RecipeTimingOverlay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquid_timing: Option<LiquidTimingOverlay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquid_timing_v2: Option<LiquidTimingOverlayV2>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boil: Option<BoilOverlay>,
}

/// Only the explicitly supported source-envelope format is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "u32", into = "u32")]
#[schemars(with = "u32")]
pub enum RecipeSourceVersion {
    V1,
}

impl TryFrom<u32> for RecipeSourceVersion {
    type Error = &'static str;
    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::V1),
            _ => Err("unsupported recipe source format version"),
        }
    }
}
impl From<RecipeSourceVersion> for u32 {
    fn from(_: RecipeSourceVersion) -> Self {
        1
    }
}

/// Compiler contract is distinct from the source store's content hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum RecipeSourceCompiler {
    #[serde(rename = "rve-recipe-1")]
    Compiler1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeSourceEnvelope {
    #[schemars(range(min = 1, max = 1))]
    pub format_version: RecipeSourceVersion,
    pub compiler: RecipeSourceCompiler,
    pub recipe: RecipeBuild,
}

impl RecipeSourceEnvelope {
    pub fn compiler1(recipe: RecipeBuild) -> Self {
        Self {
            format_version: RecipeSourceVersion::V1,
            compiler: RecipeSourceCompiler::Compiler1,
            recipe,
        }
    }
}

struct BoundedOutput(Vec<u8>);
impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_SOURCE_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other(
                "recipe source envelope exceeds byte limit",
            ));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl RecipeSourceStore {
    /// Store a losslessly round-trippable typed envelope; returns the storage hash, not a receipt hash.
    pub fn store_envelope(&self, envelope: &RecipeSourceEnvelope) -> Result<String, ProjectError> {
        self.store_envelope_cancellable(envelope, || false)
    }

    /// Serialize bounded data and wait for source publication while observing cancellation.
    pub fn store_envelope_cancellable(
        &self,
        envelope: &RecipeSourceEnvelope,
        cancelled: impl Fn() -> bool,
    ) -> Result<String, ProjectError> {
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let mut output = BoundedOutput(Vec::new());
        serde_json::to_writer(&mut output, envelope).map_err(|error| {
            if error.is_io() {
                ProjectError::Invalid("recipe source envelope exceeds byte limit".into())
            } else {
                error.into()
            }
        })?;
        // Reject values JSON cannot represent losslessly, including non-finite floating-point inputs.
        let decoded: RecipeSourceEnvelope = serde_json::from_slice(&output.0)?;
        if &decoded != envelope {
            return Err(ProjectError::Invalid(
                "recipe source envelope does not round-trip".into(),
            ));
        }
        self.store_cancellable(&output.0, cancelled)
    }

    /// Verify the content hash first, then decode the strict versioned source contract.
    pub fn load_envelope(&self, hash: &str) -> Result<Option<RecipeSourceEnvelope>, ProjectError> {
        self.load_envelope_cancellable(hash, || false)
    }

    /// Read and verify bounded bytes, then decode the strict source contract.
    pub fn load_envelope_cancellable(
        &self,
        hash: &str,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<RecipeSourceEnvelope>, ProjectError> {
        let bytes = self.load_cancellable(hash, &cancelled)?;
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        let envelope = bytes
            .map(|bytes| serde_json::from_slice(&bytes).map_err(ProjectError::from))
            .transpose()?;
        if cancelled() {
            return Err(ProjectError::Cancelled);
        }
        Ok(envelope)
    }
}
