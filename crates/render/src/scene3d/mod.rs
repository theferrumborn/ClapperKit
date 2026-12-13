//! Bounded geometry and preparation stages for native mesh viewports.
pub mod cinema;
mod radiance;

pub mod clip;
pub mod cpu;
mod depth_bridge;
pub use depth_bridge::NormalMapSource3d;
// Explicit HDR input preparation; renderer integration and IBL convolution remain separate.
pub mod environment;
#[cfg(feature = "gpu")]
pub mod gpu;
// Joint mip/footprint admission is private until the renderer consumes it.
#[cfg(feature = "gpu")]
#[allow(dead_code)]
mod gpu_filtered_resources;
// GPU footprint buffers remain private until complete scene admission is wired.
#[cfg(feature = "gpu")]
#[allow(dead_code)]
mod gpu_footprint_pack;
// Unverified filtered output remains private to its submission gate.
#[cfg(feature = "gpu")]
#[allow(dead_code)]
pub(crate) mod gpu_footprint_gate;
// The private owner keeps uploaded footprint buffers alive through GPU submission.
#[cfg(feature = "gpu")]
#[allow(dead_code)]
mod gpu_footprint_upload;
// Mip upload remains an internal experiment, not a public scene path.
#[cfg(feature = "gpu")]
#[allow(dead_code)]
mod gpu_mip_upload;
// Private upload path remains gated until textured drawing is integrated.
#[cfg(feature = "gpu")]
#[allow(dead_code)]
pub(crate) mod gpu_texture_resources;
pub mod mesh;
// Explicit-LOD mip construction is private until scene and renderer integration.
#[allow(dead_code)]
pub(crate) mod mipmap;
// Shares CPU mip chains for immutable repeated texture bindings.
#[allow(dead_code)]
mod mip_set;
pub mod prepare;
// Internal owner retains textured geometry and captured PNG handles together.
#[allow(dead_code)]
pub(crate) mod prepared_texture;
pub mod raster;
pub mod shading;
pub mod shadow;
// Opaque linear texels and explicit UV sampling are a foundation for future textured draws.
pub mod texture;
// Perspective footprint planes are experimental and not used by Scene23.
#[allow(dead_code)]
mod texture_footprint;
pub mod transform;

// This isolated test exercises actual GPU sampling, not full textured scene drawing.
#[cfg(all(test, feature = "gpu"))]
#[path = "gpu_texture_tests.rs"]
mod gpu_texture_tests;

// The explicit mip sampler is tested independently of public scene rendering.
#[cfg(all(test, feature = "gpu"))]
#[path = "gpu_texture_mip_tests.rs"]
mod gpu_texture_mip_tests;

// Compute-only hardware probe; it does not enable mip filtering in scene drawing.
#[cfg(all(test, feature = "gpu"))]
#[path = "gpu_texture_footprint_tests.rs"]
mod gpu_texture_footprint_tests;

// Resource tests submit real staging copies and keep handles live through completion.
#[cfg(all(test, feature = "gpu"))]
#[path = "gpu_texture_resources_tests.rs"]
mod gpu_texture_resources_tests;

// The canonical texture pipeline remains gated until its UV descriptors are implemented.
#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[path = "gpu_textured_draw_tests.rs"]
mod gpu_textured_draw_tests;

// Normal map shading is checked against independently tilted normals on real hardware.
#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[path = "gpu_normal_tests.rs"]
mod gpu_normal_tests;

// Perspective, directional light and specular are checked separately from the flat fixture.
#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[path = "gpu_textured_perspective_tests.rs"]
mod gpu_textured_perspective_tests;

// Research draw exercises real clipped geometry and per-pass footprint mapping.
#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[path = "gpu_mip_raster_tests.rs"]
mod gpu_mip_raster_tests;

// Full existing material and directional-light shader with experimental mip sampling.
#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[path = "gpu_mip_lighting_tests.rs"]
mod gpu_mip_lighting_tests;

// Explicitly invoked production-resolution diagnostic; no video is created.
#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[path = "gpu_mip_1080_tests.rs"]
mod gpu_mip_1080_tests;

// A shadowed textured receiver is compared separately against the CPU reference.
#[cfg(all(test, feature = "gpu", not(feature = "gpu-canonical-raster")))]
#[path = "gpu_textured_shadow_tests.rs"]
mod gpu_textured_shadow_tests;
