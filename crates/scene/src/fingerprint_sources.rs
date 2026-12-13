//! Embedded source identities for consumers that maintain persistent render caches.

// Embed each crate's own sources so path overrides identify the compiled dependency.
pub const BRUSH: &[u8] = include_bytes!("brush.rs");
pub const GLYPH_FIELD: &[u8] = include_bytes!("glyph_field.rs");
pub const PIXEL: &[u8] = include_bytes!("pixel.rs");
pub const PIXEL_STRICT: &[u8] = include_bytes!("pixel_strict.rs");
pub const VECTOR: &[u8] = include_bytes!("vector.rs");
pub const GEOMETRY: &[u8] = include_bytes!("geometry.rs");
pub const LIB: &[u8] = include_bytes!("lib.rs");
pub const VALIDATE: &[u8] = include_bytes!("validate.rs");
pub const SCHEMA_MIGRATE: &[u8] = include_bytes!("schema_migrate.rs");
pub const COMPOSITION: &[u8] = include_bytes!("composition.rs");
pub const CAMERA: &[u8] = include_bytes!("camera.rs");
pub const TEXT: &[u8] = include_bytes!("text.rs");
// Canvas anchoring admission/defaults belong to the same persistent render identity.
pub const CANVAS_TEXT: &[u8] = include_bytes!("canvas_text.rs");
pub const RIG: &[u8] = include_bytes!("rig.rs");
pub const EFFECTS: &[u8] = include_bytes!("effects.rs");
pub const LIQUID: &[u8] = include_bytes!("liquid.rs");
pub const SAMPLE: &[u8] = include_bytes!("sample.rs");
pub const TEMPORAL: &[u8] = include_bytes!("temporal.rs");
pub const AUDIO: &[u8] = include_bytes!("audio.rs");
pub const PROCEDURAL: &[u8] = include_bytes!("procedural.rs");
pub const SCENE3D: &[u8] = include_bytes!("scene3d.rs");
pub const SCENE3D_EVAL: &[u8] = include_bytes!("scene3d_eval.rs");
pub const SCENE3D_MEMORY: &[u8] = include_bytes!("scene3d_memory.rs");
// Binding validation affects geometry when animated skin preparation is consumed.
pub const SKIN3D: &[u8] = include_bytes!("skin3d.rs");
// Texture binding validation participates in the identity of textured scenes.
pub const TEXTURE3D: &[u8] = include_bytes!("texture3d.rs");

// Capture dependency configuration and the declarations that map names to sources.
pub const MANIFEST: &[u8] = include_bytes!("../Cargo.toml");
pub const SOURCE_MAP: &[u8] = include_bytes!("fingerprint_sources.rs");

// Parser and audio-driver behavior also participate in prepared scene identity.
pub const AUDIO_DRIVER: &[u8] = include_bytes!("audio_driver.rs");
pub const EXACT_NUMBERS: &[u8] = include_bytes!("exact_numbers.rs");
pub const EXACT_SCENE: &[u8] = include_bytes!("exact_scene.rs");
pub const EXACT_TAGS: &[u8] = include_bytes!("exact_tags.rs");
