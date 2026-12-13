//! Embedded source identities for consumers that maintain persistent render caches.

// Embed each crate's own sources so path overrides identify the compiled dependency.
pub const VECTOR: &[u8] = include_bytes!("vector.rs");
pub const LIB: &[u8] = include_bytes!("lib.rs");
pub const ASSETS: &[u8] = include_bytes!("assets.rs");
pub const PNG_ASSETS: &[u8] = include_bytes!("png_assets.rs");

// Capture dependency configuration and the declarations that map names to sources.
pub const MANIFEST: &[u8] = include_bytes!("../Cargo.toml");
pub const SOURCE_MAP: &[u8] = include_bytes!("fingerprint_sources.rs");
