//! Embedded source identities for consumers that maintain persistent render caches.

// Embed each crate's own sources so path overrides identify the compiled dependency.
pub const PALETTE: &[u8] = include_bytes!("palette.rs");
pub const VECTOR: &[u8] = include_bytes!("vector.rs");
pub const LIB: &[u8] = include_bytes!("lib.rs");
pub const AFFINE: &[u8] = include_bytes!("affine.rs");
pub const FRAME_SAMPLE: &[u8] = include_bytes!("frame_sample.rs");
// Shared presentation selection must invalidate renderer caches when it changes.
pub const CLIP_TIMELINE: &[u8] = include_bytes!("clip_timeline.rs");
pub const MATH3D: &[u8] = include_bytes!("math3d.rs");
// Skinning affects native geometry when consumed by the renderer preparation path.
pub const SKINNING: &[u8] = include_bytes!("skinning.rs");

// Capture dependency configuration and the declarations that map names to sources.
pub const MANIFEST: &[u8] = include_bytes!("../Cargo.toml");
pub const SOURCE_MAP: &[u8] = include_bytes!("fingerprint_sources.rs");
