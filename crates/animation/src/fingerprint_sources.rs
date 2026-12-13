//! Embedded source identities for consumers that maintain persistent render caches.

// Embed each crate's own sources so path overrides identify the compiled dependency.
pub const LIB: &[u8] = include_bytes!("lib.rs");
pub const TIMELINE: &[u8] = include_bytes!("timeline.rs");
pub const MOTION_PATH: &[u8] = include_bytes!("motion_path.rs");
pub const PARTICLES: &[u8] = include_bytes!("particles.rs");

// Capture dependency configuration and the declarations that map names to sources.
pub const MANIFEST: &[u8] = include_bytes!("../Cargo.toml");
pub const SOURCE_MAP: &[u8] = include_bytes!("fingerprint_sources.rs");
