//! Bounded opaque base-color texels and a portable manual sampling contract.
// This component has no asset I/O or scene-format fields; callers supply captured RGBA8 bytes.
use std::{fmt, mem::size_of};

pub const MAX_TEXTURE_AXIS_3D: u32 = 4096;
pub const MAX_TEXTURE_PIXELS_3D: u64 = 16_777_216;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureError3d {
    Dimensions,
    SourceBytes,
    NonOpaque,
    OutputBudget,
    Allocation,
    InvalidUv,
}

impl fmt::Display for TextureError3d {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Dimensions => "texture dimensions exceed their positive source bounds",
            Self::SourceBytes => "texture requires exactly width * height * 4 RGBA8 bytes",
            Self::NonOpaque => "base-color texture requires alpha 255 in every source texel",
            Self::OutputBudget => "texture owned-byte budget exceeded",
            Self::Allocation => "could not allocate linear texture storage",
            Self::InvalidUv => "texture coordinates must be finite",
        })
    }
}
impl std::error::Error for TextureError3d {}

/// Immutable straight linear RGBA texels with alpha exactly one.
///
/// RGB is decoded from authored sRGB before filtering. It must not be interpreted
/// as arbitrary premultiplied image data when future alpha support is added.
/// The source byte slice is borrowed only during construction. The retained
/// receipt includes this owner header and actual Vec capacity, excluding the
/// caller's source, allocator metadata and any future GPU copy. Allocator
/// over-reservation may transiently exceed the allowance before rejection.
#[derive(Debug)]
pub struct OpaqueTexture3d {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
    owned_bytes: u64,
}

fn storage_bytes(capacity: usize) -> Result<u64, TextureError3d> {
    u64::try_from(capacity)
        .ok()
        .and_then(|count| count.checked_mul(size_of::<[f32; 4]>() as u64))
        .and_then(|bytes| bytes.checked_add(size_of::<OpaqueTexture3d>() as u64))
        .ok_or(TextureError3d::OutputBudget)
}

impl OpaqueTexture3d {
    /// Decode tightly packed top-to-bottom RGBA8 rows into bounded linear storage.
    ///
    /// Conversion uses the renderer's existing sRGB function. Uploading these
    /// decoded values can share the same texel data with GPU sampling; this API
    /// alone does not establish cross-platform bitwise color conversion.
    pub fn from_rgba8(
        width: u32,
        height: u32,
        source: &[u8],
        max_owned_bytes: u64,
    ) -> Result<Self, TextureError3d> {
        if width == 0 || height == 0 || width > MAX_TEXTURE_AXIS_3D || height > MAX_TEXTURE_AXIS_3D
        {
            return Err(TextureError3d::Dimensions);
        }
        let count = u64::from(width)
            .checked_mul(u64::from(height))
            .filter(|count| *count <= MAX_TEXTURE_PIXELS_3D)
            .ok_or(TextureError3d::Dimensions)?;
        let byte_count = count
            .checked_mul(4)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or(TextureError3d::SourceBytes)?;
        if source.len() != byte_count {
            return Err(TextureError3d::SourceBytes);
        }
        // Validate the whole source before reserving the decoded payload.
        if source.chunks_exact(4).any(|pixel| pixel[3] != 255) {
            return Err(TextureError3d::NonOpaque);
        }
        let count = usize::try_from(count).map_err(|_| TextureError3d::OutputBudget)?;
        if storage_bytes(count)? > max_owned_bytes {
            return Err(TextureError3d::OutputBudget);
        }
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(count)
            .map_err(|_| TextureError3d::Allocation)?;
        let owned_bytes = storage_bytes(pixels.capacity())?;
        if owned_bytes > max_owned_bytes {
            return Err(TextureError3d::OutputBudget);
        }
        for pixel in source.chunks_exact(4) {
            pixels.push([
                crate::srgb_to_linear(f32::from(pixel[0]) / 255.0),
                crate::srgb_to_linear(f32::from(pixel[1]) / 255.0),
                crate::srgb_to_linear(f32::from(pixel[2]) / 255.0),
                1.0,
            ]);
        }
        Ok(Self {
            width,
            height,
            pixels,
            owned_bytes,
        })
    }

    pub fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub fn linear_rgba(&self) -> &[[f32; 4]] {
        &self.pixels
    }

    pub fn owned_bytes(&self) -> u64 {
        self.owned_bytes
    }

    /// Sample top-left-origin normalized UVs using clamp-to-edge bilinear filtering.
    ///
    /// Texel `(x, y)` is centered at `((x + .5)/width, (y + .5)/height)`.
    /// UV zero/one select edge texels; finite out-of-range UVs clamp to those
    /// edges. RGB filtering occurs in linear space with explicit f32 operations.
    /// No implicit derivatives, mip levels, wrapping or hardware filtering apply.
    pub fn sample_clamped(&self, uv: [f32; 2]) -> Result<[f32; 4], TextureError3d> {
        sample_clamped(self.width, self.height, &self.pixels, uv)
    }
}

// Both owners use exactly the same arithmetic and top-left texel-center contract.
fn sample_clamped(
    width: u32,
    height: u32,
    pixels: &[[f32; 4]],
    uv: [f32; 2],
) -> Result<[f32; 4], TextureError3d> {
    if !uv.iter().all(|value| value.is_finite()) {
        return Err(TextureError3d::InvalidUv);
    }
    // Clamp normalized values first so even very large finite inputs cannot overflow.
    let x = (uv[0].clamp(0.0, 1.0) * width as f32 - 0.5).clamp(0.0, (width - 1) as f32);
    let y = (uv[1].clamp(0.0, 1.0) * height as f32 - 0.5).clamp(0.0, (height - 1) as f32);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    // Private admitted dimensions and immutable storage keep all four indices in range.
    let texel = |x, y| pixels[y as usize * width as usize + x as usize];
    let a = texel(x0, y0);
    let b = texel(x1, y0);
    let c = texel(x0, y1);
    let d = texel(x1, y1);
    let mut result = [0.0; 4];
    for channel in 0..3 {
        // Keep the same two-stage arithmetic order in a future manual GPU sampler.
        let top = a[channel] * (1.0 - tx) + b[channel] * tx;
        let bottom = c[channel] * (1.0 - tx) + d[channel] * tx;
        result[channel] = top * (1.0 - ty) + bottom * ty;
    }
    result[3] = 1.0;
    Ok(result)
}

// Cache-only validation must not expand the public texture error contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachedTextureError3d {
    Source(TextureError3d),
    InvalidTexels,
}

impl fmt::Display for CachedTextureError3d {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(error) => fmt::Display::fmt(error, formatter),
            Self::InvalidTexels => {
                formatter.write_str("cached texture requires finite linear RGB within [0,1]")
            }
        }
    }
}

impl std::error::Error for CachedTextureError3d {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Source(error) => Some(error),
            Self::InvalidTexels => None,
        }
    }
}

impl From<TextureError3d> for CachedTextureError3d {
    fn from(error: TextureError3d) -> Self {
        Self::Source(error)
    }
}

/// A validated opaque view that pins the existing decoded asset allocation.
///
/// The asset cache continues charging the shared pixel capacity while this
/// handle is live. No second pixel vector is allocated and no raw Arc or Weak
/// handle is exposed.
/// An eventual prepared-scene owner must charge its handle metadata separately.
// This internal adapter awaits the versioned native-scene asset binding path.
#[allow(dead_code)]
#[derive(Clone)]
pub(crate) struct CachedOpaqueTexture3d {
    image: crate::paint::BorrowedLinearImage,
}

/// Associates a pinned texture with the exact captured source used to build it.
/// The handle owns only its ID metadata; shared decoded pixels remain charged to the asset cache.
#[allow(dead_code)]
#[derive(Clone)]
pub(crate) struct BoundOpaqueTexture3d {
    asset_id: String,
    source_hash: blake3::Hash,
    texture: CachedOpaqueTexture3d,
    preparation_work: u64,
    // A source ID can participate in several roles with different decode rules.
    role: NativeTextureRole3d,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativeTextureRole3d {
    BaseColor,
    MetallicRoughness,
    Emissive,
}

// Model-local IDs must retain the scope of their captured GLB bytes.
#[derive(Clone, Copy)]
enum NativeTextureSource3d<'a> {
    Project(&'a rve_scene::Scene),
    Scoped {
        declarations: &'a [rve_scene::Asset],
        bytes: &'a std::collections::BTreeMap<String, std::sync::Arc<[u8]>>,
        namespace: blake3::Hash,
    },
}

#[allow(dead_code)]
impl BoundOpaqueTexture3d {
    pub(crate) fn is_data_texture(&self) -> bool {
        self.role == NativeTextureRole3d::MetallicRoughness
    }
    pub(crate) fn is_emissive_texture(&self) -> bool {
        self.role == NativeTextureRole3d::Emissive
    }
    pub(crate) fn asset_id(&self) -> &str {
        &self.asset_id
    }
    pub(crate) fn source_hash(&self) -> blake3::Hash {
        self.source_hash
    }
    pub(crate) fn texture(&self) -> &CachedOpaqueTexture3d {
        &self.texture
    }
    pub(crate) fn owned_metadata_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.asset_id.capacity()
    }
    pub(crate) fn preparation_work(&self) -> u64 {
        self.preparation_work
    }
}

impl crate::Renderer {
    /// Logical upper reservation for one texture preparation attempt, including failed decode.
    #[allow(dead_code)]
    pub(crate) fn native_texture_preparation_work(
        &self,
        id: &str,
    ) -> Result<u64, crate::RenderError> {
        if id.is_empty() || id.len() > 128 {
            return Err(crate::RenderError::Asset(
                "invalid native texture asset ID".into(),
            ));
        }
        let bytes = self
            .inputs
            .asset_bytes
            .get(id)
            .ok_or_else(|| crate::RenderError::InputSnapshot(format!("missing asset {id}")))?;
        texture_preparation_work(bytes)
    }

    // The byte snapshot is checked and hashed before a decoder can admit pixels.
    fn prepare_bound_native(
        &mut self,
        source: NativeTextureSource3d<'_>,
        role: NativeTextureRole3d,
        id: &str,
        metadata_budget: u64,
        work_budget: u64,
    ) -> Result<BoundOpaqueTexture3d, crate::RenderError> {
        if id.is_empty() || id.len() > 128 {
            return Err(crate::RenderError::Asset(
                "invalid native texture asset ID".into(),
            ));
        }
        let nominal = std::mem::size_of::<BoundOpaqueTexture3d>()
            .checked_add(id.len())
            .ok_or(crate::RenderError::ResourceLimit(
                "native texture handle bytes",
            ))?;
        if nominal as u64 > metadata_budget {
            return Err(crate::RenderError::ResourceLimit(
                "native texture handle bytes",
            ));
        }
        let mut asset_id = String::new();
        asset_id
            .try_reserve_exact(id.len())
            .map_err(|_| crate::RenderError::ResourceLimit("native texture handle allocation"))?;
        let metadata = std::mem::size_of::<BoundOpaqueTexture3d>()
            .checked_add(asset_id.capacity())
            .ok_or(crate::RenderError::ResourceLimit(
                "native texture handle bytes",
            ))?;
        if metadata as u64 > metadata_budget {
            return Err(crate::RenderError::ResourceLimit(
                "native texture handle bytes",
            ));
        }
        asset_id.push_str(id);

        let bytes = match source {
            NativeTextureSource3d::Project(_) => &self.inputs.asset_bytes,
            NativeTextureSource3d::Scoped { bytes, .. } => bytes,
        };
        let captured = bytes
            .get(id)
            .ok_or_else(|| crate::RenderError::InputSnapshot(format!("missing asset {id}")))?;
        // Caller reserves work for every attempt, including failed decodes.
        let preparation_work = texture_preparation_work(captured)?;
        if preparation_work > work_budget.min(1_000_000_000) {
            return Err(crate::RenderError::ResourceLimit(
                "native texture preparation work",
            ));
        }
        let source_hash = blake3::hash(captured);
        let texture = match (source, role) {
            (NativeTextureSource3d::Project(scene), NativeTextureRole3d::BaseColor) => {
                self.prepare_native_texture(scene, id)?
            }
            (NativeTextureSource3d::Project(scene), NativeTextureRole3d::MetallicRoughness) => {
                self.prepare_native_data_texture_project(scene, id)?
            }
            (NativeTextureSource3d::Project(scene), NativeTextureRole3d::Emissive) => {
                self.prepare_native_emissive_texture_project(scene, id)?
            }
            (
                NativeTextureSource3d::Scoped {
                    declarations,
                    bytes,
                    namespace,
                },
                role,
            ) => {
                let captured = crate::paint::RasterAssets {
                    declarations,
                    bytes,
                    namespace: Some(namespace),
                };
                match role {
                    NativeTextureRole3d::MetallicRoughness => {
                        self.prepare_native_data_texture(captured, id)?
                    }
                    NativeTextureRole3d::Emissive => {
                        self.prepare_native_emissive_texture(captured, id)?
                    }
                    // The base-color scoped path retains its own admission rules.
                    NativeTextureRole3d::BaseColor => {
                        self.prepare_native_texture_scoped(declarations, bytes, namespace, id)?
                    }
                }
            }
        };
        Ok(BoundOpaqueTexture3d {
            asset_id,
            source_hash,
            texture,
            preparation_work,
            role,
        })
    }

    #[allow(dead_code)]
    pub(crate) fn prepare_bound_native_texture(
        &mut self,
        scene: &rve_scene::Scene,
        id: &str,
        metadata_budget: u64,
        work_budget: u64,
    ) -> Result<BoundOpaqueTexture3d, crate::RenderError> {
        self.prepare_bound_native(
            NativeTextureSource3d::Project(scene),
            NativeTextureRole3d::BaseColor,
            id,
            metadata_budget,
            work_budget,
        )
    }

    #[allow(dead_code)]
    pub(crate) fn prepare_bound_native_texture_scoped(
        &mut self,
        declarations: &[rve_scene::Asset],
        bytes: &std::collections::BTreeMap<String, std::sync::Arc<[u8]>>,
        namespace: blake3::Hash,
        id: &str,
        metadata_budget: u64,
        work_budget: u64,
    ) -> Result<BoundOpaqueTexture3d, crate::RenderError> {
        self.prepare_bound_native(
            NativeTextureSource3d::Scoped {
                declarations,
                bytes,
                namespace,
            },
            NativeTextureRole3d::BaseColor,
            id,
            metadata_budget,
            work_budget,
        )
    }

    #[allow(dead_code)]
    pub(crate) fn prepare_bound_native_data_texture(
        &mut self,
        scene: &rve_scene::Scene,
        id: &str,
        metadata_budget: u64,
        work_budget: u64,
    ) -> Result<BoundOpaqueTexture3d, crate::RenderError> {
        self.prepare_bound_native(
            NativeTextureSource3d::Project(scene),
            NativeTextureRole3d::MetallicRoughness,
            id,
            metadata_budget,
            work_budget,
        )
    }

    #[allow(dead_code)]
    pub(crate) fn prepare_bound_native_data_texture_scoped(
        &mut self,
        declarations: &[rve_scene::Asset],
        bytes: &std::collections::BTreeMap<String, std::sync::Arc<[u8]>>,
        namespace: blake3::Hash,
        id: &str,
        metadata_budget: u64,
        work_budget: u64,
    ) -> Result<BoundOpaqueTexture3d, crate::RenderError> {
        self.prepare_bound_native(
            NativeTextureSource3d::Scoped {
                declarations,
                bytes,
                namespace,
            },
            NativeTextureRole3d::MetallicRoughness,
            id,
            metadata_budget,
            work_budget,
        )
    }

    #[allow(dead_code)]
    pub(crate) fn prepare_bound_native_emissive_texture(
        &mut self,
        scene: &rve_scene::Scene,
        id: &str,
        metadata_budget: u64,
        work_budget: u64,
    ) -> Result<BoundOpaqueTexture3d, crate::RenderError> {
        self.prepare_bound_native(
            NativeTextureSource3d::Project(scene),
            NativeTextureRole3d::Emissive,
            id,
            metadata_budget,
            work_budget,
        )
    }

    #[allow(dead_code)]
    pub(crate) fn prepare_bound_native_emissive_texture_scoped(
        &mut self,
        declarations: &[rve_scene::Asset],
        bytes: &std::collections::BTreeMap<String, std::sync::Arc<[u8]>>,
        namespace: blake3::Hash,
        id: &str,
        metadata_budget: u64,
        work_budget: u64,
    ) -> Result<BoundOpaqueTexture3d, crate::RenderError> {
        self.prepare_bound_native(
            NativeTextureSource3d::Scoped {
                declarations,
                bytes,
                namespace,
            },
            NativeTextureRole3d::Emissive,
            id,
            metadata_budget,
            work_budget,
        )
    }
}

/// Validate a captured PNG against the opaque native-3D texture contract.
/// Returns logical work charged to the caller; decoded pixels are not retained.
pub fn validate_opaque_png3d(bytes: &[u8], work_budget: u64) -> Result<u64, crate::RenderError> {
    // Check native dimensions and work before the bounded PNG decoder allocates.
    let work = texture_preparation_work(bytes)?;
    if work > work_budget.min(1_000_000_000) {
        return Err(crate::RenderError::ResourceLimit(
            "native texture validation work",
        ));
    }
    let image = rve_graphics::rasterize_png(bytes, &rve_graphics::PngLimits::default())
        .map_err(|cause| crate::RenderError::Asset(cause.to_string()))?;
    if image.rgba.chunks_exact(4).any(|pixel| pixel[3] != 255) {
        return Err(crate::RenderError::Asset(
            "native texture requires opaque PNG pixels".into(),
        ));
    }
    Ok(work)
}

/// Validate a bounded data PNG while retaining alpha-independent source channels.
pub fn validate_data_png3d(bytes: &[u8], work_budget: u64) -> Result<u64, crate::RenderError> {
    let work = texture_preparation_work(bytes)?;
    if work > work_budget.min(1_000_000_000) {
        return Err(crate::RenderError::ResourceLimit(
            "native texture validation work",
        ));
    }
    rve_graphics::rasterize_png_data(bytes, &rve_graphics::PngLimits::default())
        .map_err(|cause| crate::RenderError::Asset(cause.to_string()))?;
    Ok(work)
}

// Read bounded dimensions without constructing a decoder or allocating pixels.
pub(super) fn texture_png_pixel_count(bytes: &[u8]) -> Result<u64, crate::RenderError> {
    let header = bytes
        .get(..24)
        .filter(|h| {
            h[..8] == *b"\x89PNG\r\n\x1a\n"
                && h[8..12] == 13u32.to_be_bytes()
                && h[12..16] == *b"IHDR"
        })
        .ok_or_else(|| crate::RenderError::Asset("PNG header missing".into()))?;
    let width = u32::from_be_bytes(header[16..20].try_into().expect("checked PNG width"));
    let height = u32::from_be_bytes(header[20..24].try_into().expect("checked PNG height"));
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > MAX_TEXTURE_AXIS_3D
        || height > MAX_TEXTURE_AXIS_3D
        || pixels > MAX_TEXTURE_PIXELS_3D
    {
        return Err(crate::RenderError::Asset(
            "native texture dimensions exceed bounds".into(),
        ));
    }
    Ok(pixels)
}

pub(super) fn texture_preparation_work(bytes: &[u8]) -> Result<u64, crate::RenderError> {
    let pixels = texture_png_pixel_count(bytes)?;
    // Eight source scans and 32 units per texel model decoder and validation work;
    // these are logical units, not a measured instruction-count guarantee.
    (bytes.len() as u64)
        .checked_mul(8)
        .and_then(|n| pixels.checked_mul(32).and_then(|p| n.checked_add(p)))
        .ok_or(crate::RenderError::ResourceLimit(
            "native texture preparation work",
        ))
}

#[allow(dead_code)]
impl CachedOpaqueTexture3d {
    pub(crate) fn from_cached(
        image: crate::paint::BorrowedLinearImage,
    ) -> Result<Self, CachedTextureError3d> {
        if image.width == 0
            || image.height == 0
            || image.width > MAX_TEXTURE_AXIS_3D
            || image.height > MAX_TEXTURE_AXIS_3D
        {
            return Err(TextureError3d::Dimensions.into());
        }
        let count = u64::from(image.width) * u64::from(image.height);
        if count > MAX_TEXTURE_PIXELS_3D || count != image.pixels.len() as u64 {
            return Err(TextureError3d::Dimensions.into());
        }
        // Alpha-one premultiplied texels are also straight RGB; reject every
        // non-opaque texel before granting that interpretation to the sampler.
        for pixel in &image.pixels {
            if pixel[3] != 1.0 {
                return Err(TextureError3d::NonOpaque.into());
            }
            if !pixel[..3]
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
            {
                return Err(CachedTextureError3d::InvalidTexels);
            }
        }
        Ok(Self { image })
    }

    pub(crate) fn size(&self) -> [u32; 2] {
        [self.image.width, self.image.height]
    }

    pub(crate) fn linear_rgba(&self) -> &[[f32; 4]] {
        &self.image.pixels
    }

    // The cache holds a shared image, including spare pixel capacity and Arc metadata.
    pub(crate) fn retained_image_bytes(&self) -> Option<u64> {
        let pixels = self
            .image
            .pixels
            .capacity()
            .checked_mul(size_of::<[f32; 4]>())?;
        let image = size_of::<crate::paint::LinearImage>()
            .checked_add(2 * size_of::<usize>())?
            .checked_add(self.image.svg_surface_bytes)?
            .checked_add(pixels)?;
        u64::try_from(image).ok()
    }

    pub(crate) fn sample_clamped(&self, uv: [f32; 2]) -> Result<[f32; 4], TextureError3d> {
        sample_clamped(self.image.width, self.image.height, &self.image.pixels, uv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: u64 = 1024 * 1024;

    fn grid() -> OpaqueTexture3d {
        // Distinct corners make accidental vertical or horizontal reversal observable.
        OpaqueTexture3d::from_rgba8(
            2,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
            ROOM,
        )
        .unwrap()
    }

    #[test]
    fn normalized_centers_edges_and_top_left_orientation_are_explicit() {
        let texture = grid();
        assert_eq!(texture.size(), [2, 2]);
        for (uv, expected) in [
            ([0.25, 0.25], [1.0, 0.0, 0.0, 1.0]),
            ([0.75, 0.25], [0.0, 1.0, 0.0, 1.0]),
            ([0.25, 0.75], [0.0, 0.0, 1.0, 1.0]),
            ([0.75, 0.75], [1.0, 1.0, 1.0, 1.0]),
            ([-f32::MAX, -f32::MAX], [1.0, 0.0, 0.0, 1.0]),
            ([f32::MAX, f32::MAX], [1.0, 1.0, 1.0, 1.0]),
        ] {
            assert_eq!(texture.sample_clamped(uv).unwrap(), expected);
        }
        assert_eq!(
            texture.sample_clamped([0.5, 0.5]).unwrap(),
            [0.5, 0.5, 0.5, 1.0]
        );
    }

    #[test]
    fn filtering_uses_decoded_linear_texels_and_singleton_dimensions() {
        let texture =
            OpaqueTexture3d::from_rgba8(2, 1, &[0, 0, 0, 255, 128, 128, 128, 255], ROOM).unwrap();
        let decoded = crate::srgb_to_linear(128.0 / 255.0);
        assert_eq!(texture.linear_rgba()[1], [decoded, decoded, decoded, 1.0]);
        assert_eq!(
            texture.sample_clamped([0.5, 0.9]).unwrap(),
            [decoded * 0.5, decoded * 0.5, decoded * 0.5, 1.0]
        );
        let singleton = OpaqueTexture3d::from_rgba8(1, 1, &[12, 34, 56, 255], ROOM).unwrap();
        assert_eq!(
            singleton.sample_clamped([0.0, 1.0]).unwrap(),
            singleton.linear_rgba()[0]
        );
    }

    #[test]
    fn invalid_sources_uvs_and_memory_allowances_fail() {
        assert!(matches!(
            OpaqueTexture3d::from_rgba8(0, 1, &[], ROOM),
            Err(TextureError3d::Dimensions)
        ));
        assert!(matches!(
            OpaqueTexture3d::from_rgba8(u32::MAX, 1, &[], ROOM),
            Err(TextureError3d::Dimensions)
        ));
        assert!(matches!(
            OpaqueTexture3d::from_rgba8(1, 1, &[0, 0, 0], ROOM),
            Err(TextureError3d::SourceBytes)
        ));
        assert!(matches!(
            OpaqueTexture3d::from_rgba8(1, 1, &[0, 0, 0, 254], ROOM),
            Err(TextureError3d::NonOpaque)
        ));
        assert!(matches!(
            OpaqueTexture3d::from_rgba8(1, 1, &[0, 0, 0, 255], 0),
            Err(TextureError3d::OutputBudget)
        ));
        let texture = grid();
        assert_eq!(
            texture.owned_bytes(),
            size_of::<OpaqueTexture3d>() as u64 + texture.pixels.capacity() as u64 * 16
        );
        assert!(matches!(
            OpaqueTexture3d::from_rgba8(2, 2, &[255; 16], texture.owned_bytes() - 1),
            Err(TextureError3d::OutputBudget)
        ));
        for uv in [
            [f32::NAN, 0.0],
            [0.0, f32::INFINITY],
            [f32::NEG_INFINITY, 0.0],
        ] {
            assert_eq!(texture.sample_clamped(uv), Err(TextureError3d::InvalidUv));
        }
    }

    fn captured_png(
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> (
        crate::paint::AssetCache,
        rve_scene::Scene,
        rve_scene::Content,
        crate::RendererInputs,
    ) {
        // Use the real PNG decoder/cache path and immutable captured bytes.
        let mut encoded = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut encoded, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(pixels).unwrap();
            writer.finish().unwrap();
        }
        let scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"cached opaque texture","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"layers":[],
            "assets":[{"id":"texture","path":"texture.png","kind":"png"}]
        }))
        .unwrap();
        let content = serde_json::from_value(serde_json::json!({
            "type":"image","asset":"texture","width":1,"height":1
        }))
        .unwrap();
        let mut inputs = crate::RendererInputs::default();
        inputs
            .asset_bytes
            .insert("texture".into(), std::sync::Arc::from(encoded));
        (crate::paint::AssetCache::default(), scene, content, inputs)
    }

    #[test]
    fn data_texture_retains_transparent_channels_and_separates_cache_roles() {
        for data_first in [true, false] {
            let (_, scene, _, inputs) = captured_png(1, 1, &[11, 128, 64, 255]);
            let mut renderer =
                crate::Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
            let (color, data) = if data_first {
                let data = renderer
                    .prepare_bound_native_data_texture(&scene, "texture", ROOM, 1_000_000)
                    .unwrap();
                let color = renderer
                    .prepare_bound_native_texture(&scene, "texture", ROOM, 1_000_000)
                    .unwrap();
                (color, data)
            } else {
                let color = renderer
                    .prepare_bound_native_texture(&scene, "texture", ROOM, 1_000_000)
                    .unwrap();
                let data = renderer
                    .prepare_bound_native_data_texture(&scene, "texture", ROOM, 1_000_000)
                    .unwrap();
                (color, data)
            };
            assert_eq!(
                data.texture().linear_rgba()[0],
                [11.0 / 255.0, 128.0 / 255.0, 64.0 / 255.0, 1.0]
            );
            assert_eq!(
                color.texture().linear_rgba()[0][1],
                crate::srgb_to_linear(128.0 / 255.0)
            );
            assert_ne!(
                data.texture().linear_rgba().as_ptr(),
                color.texture().linear_rgba().as_ptr()
            );
        }
        let (_, scene, content, inputs) = captured_png(1, 1, &[11, 128, 64, 0]);
        let source = inputs.asset_bytes.get("texture").unwrap().clone();
        assert!(validate_data_png3d(&source, 1_000_000).is_ok());
        assert!(validate_opaque_png3d(&source, 1_000_000).is_err());
        let mut renderer =
            crate::Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        let data = renderer
            .prepare_bound_native_data_texture(&scene, "texture", ROOM, 1_000_000)
            .unwrap();
        assert_eq!(
            data.texture().linear_rgba()[0],
            [11.0 / 255.0, 128.0 / 255.0, 64.0 / 255.0, 1.0]
        );
        // A later ordinary image decode preserves its transparent-black behavior.
        let image = renderer
            .asset_cache
            .get(&scene, &content, &renderer.inputs)
            .unwrap();
        assert_eq!(image.pixels[0], [0.0; 4]);
    }

    #[test]
    fn cached_opaque_texture_shares_decoded_pixels_and_pins_their_lifetime() {
        let rgba = [
            255, 0, 0, 255, 0, 128, 0, 255, 0, 0, 255, 255, 128, 128, 128, 255,
        ];
        let (mut cache, scene, content, inputs) = captured_png(2, 2, &rgba);
        // A native binding and an ordinary image layer must share one cache entry.
        let decoded = cache.get_png_by_id(&scene, "texture", &inputs).unwrap();
        let pointer = decoded.pixels.as_ptr();
        let texture = CachedOpaqueTexture3d::from_cached(decoded).unwrap();
        let same =
            CachedOpaqueTexture3d::from_cached(cache.get(&scene, &content, &inputs).unwrap())
                .unwrap();
        let owned = OpaqueTexture3d::from_rgba8(2, 2, &rgba, ROOM).unwrap();
        assert_eq!(texture.size(), [2, 2]);
        assert_eq!(texture.linear_rgba().as_ptr(), pointer);
        assert_eq!(same.linear_rgba().as_ptr(), pointer);
        assert_eq!(texture.linear_rgba(), owned.linear_rgba());
        for uv in [
            [0.25, 0.25],
            [0.75, 0.25],
            [0.5, 0.5],
            [0.27, 0.61],
            [-f32::MAX, f32::MAX],
        ] {
            assert_eq!(texture.sample_clamped(uv), owned.sample_clamped(uv));
        }
        assert_eq!(
            texture.sample_clamped([f32::NAN, 0.5]),
            Err(TextureError3d::InvalidUv)
        );
        assert_eq!(
            texture.sample_clamped([0.5, f32::INFINITY]),
            Err(TextureError3d::InvalidUv)
        );
        // Dropping the cache and captured input must not invalidate the pinned allocation.
        let cloned = texture.clone();
        drop(texture);
        drop(same);
        drop(cache);
        drop(inputs);
        assert_eq!(cloned.linear_rgba().as_ptr(), pointer);
        assert_eq!(
            cloned.sample_clamped([0.5, 0.5]),
            owned.sample_clamped([0.5, 0.5])
        );
    }

    #[test]
    fn native_png_binding_rejects_absent_scene_asset_or_snapshot() {
        let (mut cache, scene, _content, inputs) = captured_png(1, 1, &[255; 4]);
        // These errors arise before any decoded image can be published.
        assert!(matches!(
            cache.get_png_by_id(&scene, "missing", &inputs),
            Err(crate::RenderError::Asset(_))
        ));
        assert!(matches!(
            cache.get_png_by_id(&scene, "texture", &crate::RendererInputs::default()),
            Err(crate::RenderError::InputSnapshot(_))
        ));
        let image = cache.get_png_by_id(&scene, "texture", &inputs).unwrap();
        let mut wrong_kind = scene.clone();
        wrong_kind.assets[0].kind = rve_scene::AssetKind::Svg;
        // Cached content cannot bypass the scene's declared asset kind.
        assert!(matches!(
            cache.get_png_by_id(&wrong_kind, "texture", &inputs),
            Err(crate::RenderError::Asset(_))
        ));
        // A warm entry must not hide missing or changed immutable input bytes.
        assert!(matches!(
            cache.get_png_by_id(&scene, "texture", &crate::RendererInputs::default()),
            Err(crate::RenderError::InputSnapshot(_))
        ));
        let mut changed = inputs.clone();
        changed
            .asset_bytes
            .insert("texture".into(), std::sync::Arc::from(&b"different"[..]));
        assert!(matches!(
            cache.get_png_by_id(&scene, "texture", &changed),
            Err(crate::RenderError::InputSnapshot(_))
        ));
        // Reallocated but identical snapshots remain valid and share the cached pixels.
        let mut equal = inputs.clone();
        equal.asset_bytes.insert(
            "texture".into(),
            std::sync::Arc::from(inputs.asset_bytes["texture"].as_ref()),
        );
        assert_eq!(
            cache
                .get_png_by_id(&scene, "texture", &equal)
                .unwrap()
                .pixels
                .as_ptr(),
            image.pixels.as_ptr()
        );
        assert_eq!(
            CachedOpaqueTexture3d::from_cached(image).unwrap().size(),
            [1, 1]
        );
    }

    #[test]
    fn native_texture_preparation_admits_decoder_before_loading_and_reuses_warm_png() {
        let (_, scene, content, inputs) = captured_png(1, 1, &[255, 128, 0, 255]);
        let mut renderer =
            crate::Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        // Native and 2D PNGs must reserve exactly the same decoder allowance.
        assert_eq!(
            renderer
                .asset_cache
                .native_png_preparation_bytes("texture", &renderer.inputs),
            renderer
                .asset_cache
                .png_preparation_bytes(&content, &renderer.inputs)
        );
        // A rejected admission must leave the PNG cache cold.
        assert!(matches!(
            renderer.prepare_native_texture_with_limit(&scene, "texture", 0),
            Err(crate::RenderError::ResourceLimit(_))
        ));
        assert!(renderer.asset_cache.needs_png_decode(&content));
        let prepared = renderer.prepare_native_texture(&scene, "texture").unwrap();
        assert!(!renderer.asset_cache.needs_png_decode(&content));
        assert_eq!(
            renderer
                .asset_cache
                .native_png_preparation_bytes("texture", &renderer.inputs),
            None
        );
        // A warm PNG incurs no decoder preparation and shares its pinned linear allocation.
        let warm = renderer
            .prepare_native_texture_with_limit(&scene, "texture", 0)
            .unwrap();
        assert_eq!(prepared.linear_rgba().as_ptr(), warm.linear_rgba().as_ptr());
        assert_eq!(
            prepared.sample_clamped([0.5, 0.5]),
            warm.sample_clamped([0.5, 0.5])
        );
    }

    #[test]
    fn bound_texture_precharges_metadata_and_source_work() {
        let (_, scene, content, inputs) = captured_png(1, 1, &[255; 4]);
        let mut renderer =
            crate::Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        let work = renderer.native_texture_preparation_work("texture").unwrap();
        // Rejected handle budgets must not populate the image cache.
        assert!(
            renderer
                .prepare_bound_native_texture(&scene, "texture", 0, u64::MAX)
                .is_err()
        );
        assert!(
            renderer
                .prepare_bound_native_texture(&scene, "texture", u64::MAX, work - 1)
                .is_err()
        );
        assert!(renderer.asset_cache.needs_png_decode(&content));
        let bound = renderer
            .prepare_bound_native_texture(&scene, "texture", u64::MAX, work)
            .unwrap();
        assert!(
            bound.owned_metadata_bytes()
                >= std::mem::size_of::<BoundOpaqueTexture3d>() + "texture".len()
        );
        assert_eq!(bound.preparation_work(), work);
    }

    #[test]
    fn invalid_native_input_does_not_release_live_render_targets() {
        let (_, scene, _, inputs) = captured_png(1, 1, &[255; 4]);
        let mut renderer =
            crate::Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        renderer.render(&scene, 0).unwrap();
        let live = renderer.preparation_backend_live_bytes().unwrap();
        assert!(live > 0);
        // This limit fits the modeled fixed reservation but not the live target too.
        let decoder = renderer
            .asset_cache
            .native_png_preparation_bytes("missing", &renderer.inputs)
            .unwrap();
        let limit =
            renderer.retained_memory_allowance() + crate::prepared::MAX_PREPARED_BYTES + decoder;
        assert!(matches!(
            renderer.prepare_native_texture_with_limit(&scene, "missing", limit),
            Err(crate::RenderError::Asset(_))
        ));
        assert_eq!(renderer.preparation_backend_live_bytes().unwrap(), live);
    }

    #[test]
    fn transparent_native_png_is_not_published_to_the_shared_cache() {
        let (_, scene, content, inputs) = captured_png(1, 1, &[255, 0, 0, 128]);
        let mut renderer =
            crate::Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        let generation = renderer.asset_cache.eviction_generation();
        // Native rejection occurs before cache publication, while 2D alpha remains supported.
        assert!(matches!(
            renderer.prepare_native_texture(&scene, "texture"),
            Err(crate::RenderError::Asset(_))
        ));
        assert!(renderer.asset_cache.needs_png_decode(&content));
        assert_eq!(renderer.asset_cache.eviction_generation(), generation);
        let image = renderer
            .asset_cache
            .get(&scene, &content, &renderer.inputs)
            .unwrap();
        assert!(image.pixels[0][3] < 1.0);
    }

    #[test]
    fn oversize_native_png_is_rejected_before_decoder_admission() {
        let width = MAX_TEXTURE_AXIS_3D + 1;
        let rgba = vec![255; width as usize * 4];
        let (_, scene, content, inputs) = captured_png(width, 1, &rgba);
        let mut renderer =
            crate::Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        // The native-axis error wins over a zero decoder allowance without publishing pixels.
        assert!(matches!(
            renderer.prepare_native_texture_with_limit(&scene, "texture", 0),
            Err(crate::RenderError::Asset(_))
        ));
        assert!(renderer.asset_cache.needs_png_decode(&content));
    }

    #[test]
    fn cached_texture_rejects_nonopaque_png_and_texture_axis_overflow() {
        for alpha in [0, 128, 254] {
            let (mut cache, scene, content, inputs) = captured_png(1, 1, &[255, 128, 64, alpha]);
            let decoded = cache.get(&scene, &content, &inputs).unwrap();
            assert!(matches!(
                CachedOpaqueTexture3d::from_cached(decoded),
                Err(CachedTextureError3d::Source(TextureError3d::NonOpaque))
            ));
        }
        // The generic image cache permits this narrow PNG, but native textures do not.
        let width = MAX_TEXTURE_AXIS_3D + 1;
        let rgba = vec![255; width as usize * 4];
        let (mut cache, scene, content, inputs) = captured_png(width, 1, &rgba);
        let decoded = cache.get(&scene, &content, &inputs).unwrap();
        assert!(matches!(
            CachedOpaqueTexture3d::from_cached(decoded),
            Err(CachedTextureError3d::Source(TextureError3d::Dimensions))
        ));
    }
    #[test]
    fn opaque_png_admission_checks_texels_and_work_boundary() {
        let (_, _, _, inputs) = captured_png(1, 1, &[10, 20, 30, 255]);
        let bytes = &inputs.asset_bytes["texture"];
        let work = texture_preparation_work(bytes).unwrap();
        assert_eq!(validate_opaque_png3d(bytes, work).unwrap(), work);
        assert!(matches!(
            validate_opaque_png3d(bytes, work - 1),
            Err(crate::RenderError::ResourceLimit(_))
        ));
        let (_, _, _, alpha_inputs) = captured_png(1, 1, &[10, 20, 30, 128]);
        assert!(matches!(
            validate_opaque_png3d(&alpha_inputs.asset_bytes["texture"], u64::MAX),
            Err(crate::RenderError::Asset(_))
        ));
        // A truncated PNG cannot pass just because its IHDR and dimensions are valid.
        assert!(validate_opaque_png3d(&bytes[..24], u64::MAX).is_err());
    }
}
