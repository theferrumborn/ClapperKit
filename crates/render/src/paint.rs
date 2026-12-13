//! Shared linear paint math and bounded immutable asset decoding.

use crate::{Affine, RenderError, RendererInputs, premultiply_srgb};
use rve_scene::{Content, Gradient, Scene};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub(super) const MAX_DECODED_ASSET_BYTES: usize = 256 * 1024 * 1024;
// Pixel capacity and cache bookkeeping are independent pools.
pub(super) const MAX_ASSET_CACHE_METADATA_BYTES: usize = 2 * 1024 * 1024;
const MAX_ASSET_CACHE_ENTRIES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct AssetKey {
    pub data: bool,
    // Distinct sRGB color data whose source alpha is ignored.
    pub emissive: bool,
    // Project images and GLB-local images can have identical authored IDs.
    pub namespace: Option<blake3::Hash>,
    pub id: String,
    pub width: u32,
    pub height: u32,
}

// Borrowed declarations and bytes always come from the same immutable snapshot.
#[derive(Clone, Copy)]
pub(super) struct RasterAssets<'a> {
    pub declarations: &'a [rve_scene::Asset],
    pub bytes: &'a BTreeMap<String, Arc<[u8]>>,
    pub namespace: Option<blake3::Hash>,
}

impl<'a> RasterAssets<'a> {
    fn project(scene: &'a Scene, inputs: &'a RendererInputs) -> Self {
        Self {
            declarations: &scene.assets,
            bytes: &inputs.asset_bytes,
            namespace: None,
        }
    }
}

// Keep immutable static assets in their original domain while distinguishing
// every captured clip frame, including frames with identical dimensions.
#[cfg(feature = "gpu")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AssetUploadKey {
    Static(AssetKey),
    Clip {
        asset: String,
        frame: blake3::Hash,
        width: u32,
        height: u32,
    },
}

pub(super) struct LinearImage {
    #[cfg(feature = "gpu")]
    pub key: AssetUploadKey,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[f32; 4]>,
    // Retained so an evicted SVG can reserve its original validated surface model.
    pub svg_surface_bytes: usize,
}

// This bridge does not yet expose a scene clip or provider rendering API.
// The caller remains responsible for accounting the input snapshot and this
// returned allocation together with all other live renderer resources.
#[allow(dead_code)]
pub(super) fn linear_image_from_clip_snapshot(
    asset: &str,
    snapshot: &crate::ClipFrameSnapshot,
    max_linear_bytes: usize,
) -> Result<LinearImage, RenderError> {
    if asset.is_empty() || asset.len() > 1024 {
        return Err(RenderError::ResourceLimit("clip asset identifier"));
    }
    let count = usize::try_from(u64::from(snapshot.width()) * u64::from(snapshot.height()))
        .map_err(|_| RenderError::ResourceLimit("clip linear dimensions"))?;
    let bytes = count
        .checked_mul(std::mem::size_of::<[f32; 4]>())
        .ok_or(RenderError::ResourceLimit("clip linear bytes"))?;
    let limit = max_linear_bytes.min(MAX_DECODED_ASSET_BYTES);
    if bytes > limit {
        return Err(RenderError::ResourceLimit("clip linear bytes"));
    }
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(count)
        .map_err(|_| RenderError::ResourceLimit("clip linear allocation"))?;
    if pixels
        .capacity()
        .checked_mul(std::mem::size_of::<[f32; 4]>())
        .is_none_or(|n| n > limit)
    {
        return Err(RenderError::ResourceLimit("clip linear capacity"));
    }
    for pixel in snapshot.rgba().chunks_exact(4) {
        pixels.push(premultiply_srgb([
            f32::from(pixel[0]) / 255.0,
            f32::from(pixel[1]) / 255.0,
            f32::from(pixel[2]) / 255.0,
            f32::from(pixel[3]) / 255.0,
        ]));
    }
    Ok(LinearImage {
        #[cfg(feature = "gpu")]
        key: AssetUploadKey::Clip {
            asset: asset.to_owned(),
            frame: snapshot.identity(),
            width: snapshot.width(),
            height: snapshot.height(),
        },
        width: snapshot.width(),
        height: snapshot.height(),
        pixels,
        svg_surface_bytes: 0,
    })
}

// Callers can clone this borrow, but cannot obtain the Arc or create a Weak handle.
#[derive(Clone)]
pub(super) struct BorrowedLinearImage(Arc<LinearImage>);

impl std::ops::Deref for BorrowedLinearImage {
    type Target = LinearImage;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

struct Entry {
    image: Arc<LinearImage>,
    age: u64,
    // PNG identity protects native bindings from reusing a different input snapshot.
    png_source_hash: Option<blake3::Hash>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RasterKind {
    Svg,
    Png,
    // Native textures require opaque PNG pixels, unlike ordinary 2D assets.
    NativeOpaquePng,
    NativeDataPng,
    NativeEmissivePng,
}

struct IndexedEntry {
    image: Arc<rve_graphics::IndexedRasterImage>,
    bytes: usize,
}

// The private Arc is never exposed, so an outside Weak cannot race an eviction.
fn linear_image_has_external_handles(image: &Arc<LinearImage>) -> bool {
    Arc::strong_count(image) > 1
}

#[derive(Default)]
pub(super) struct AssetCache {
    entries: HashMap<AssetKey, Entry>,
    indexed: HashMap<String, IndexedEntry>,
    bytes: usize,
    tick: u64,
    // Saturation makes subsequent prepared frames conservatively assume eviction is possible.
    eviction_generation: u64,
}

impl AssetCache {
    #[cfg(feature = "gpu")]
    pub(super) fn check_gpu_reuse(
        &self,
        key: &AssetKey,
        bytes: usize,
    ) -> Result<bool, RenderError> {
        if self.entries.contains_key(key) {
            return Ok(false);
        }
        // A later GPU eviction must still be able to decode this immutable input.
        self.check_entry_capacity()?;
        self.check_reservation(bytes)?;
        Ok(true)
    }

    pub(super) fn prepare_svg_for_admission(
        &self,
        scene: &Scene,
        content: &Content,
        inputs: &RendererInputs,
    ) -> Result<Option<rve_graphics::PreparedSvgRaster>, RenderError> {
        let Content::Svg {
            asset,
            width,
            height,
        } = content
        else {
            return Ok(None);
        };
        let (width, height) = (dimension(*width)?, dimension(*height)?);
        let key = AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: asset.clone(),
            width,
            height,
        };
        if self.entries.contains_key(&key) {
            return Ok(None);
        }
        self.check_entry_capacity()?;
        if !scene.assets.iter().any(|entry| entry.id == *asset) {
            return Err(RenderError::Asset(format!("unknown asset {asset}")));
        }
        let bytes = inputs
            .asset_bytes
            .get(asset)
            .ok_or_else(|| RenderError::InputSnapshot(format!("missing asset {asset}")))?;
        let allocation = usize::try_from(u64::from(width) * u64::from(height))
            .ok()
            .and_then(|n| n.checked_mul(16))
            .ok_or(RenderError::ResourceLimit(
                "decoded linear asset dimensions",
            ))?;
        self.check_reservation(allocation)?;
        // Parser memory is not byte-accounted; the returned surface model is admitted separately.
        let prepared = rve_graphics::prepare_svg_raster(
            bytes,
            width,
            height,
            &rve_graphics::SvgLimits::default(),
        )
        .map_err(|error| RenderError::Asset(error.to_string()))?;
        Ok(Some(prepared))
    }

    pub(super) fn needs_png_decode(&self, content: &Content) -> bool {
        // PNG image keys preserve native dimensions; SVG has a separate preparation path.
        match content {
            Content::Image { asset, .. } | Content::ImageRegion { asset, .. } => {
                !self.entries.contains_key(&AssetKey {
                    data: false,
                    emissive: false,
                    namespace: None,
                    id: asset.clone(),
                    width: 0,
                    height: 0,
                })
            }
            Content::IndexedImage { asset, .. } => !self.indexed.contains_key(asset),
            _ => false,
        }
    }

    pub(super) fn png_preparation_bytes(
        &self,
        content: &Content,
        inputs: &RendererInputs,
    ) -> Option<usize> {
        if !self.needs_png_decode(content) {
            return None;
        }
        Self::png_decoder_bytes(content, inputs)
    }

    pub(super) fn png_decoder_bytes(content: &Content, inputs: &RendererInputs) -> Option<usize> {
        let (asset, indexed) = match content {
            Content::Image { asset, .. } | Content::ImageRegion { asset, .. } => {
                (asset.as_str(), false)
            }
            Content::IndexedImage { asset, .. } => (asset.as_str(), true),
            _ => return None,
        };
        Some(Self::png_decoder_bytes_from_source(
            inputs.asset_bytes.get(asset).map(Arc::as_ref),
            indexed,
        ))
    }

    // A native texture uses the ordinary PNG pool and the same decoder allowance.
    pub(crate) fn native_png_preparation_bytes(
        &self,
        id: &str,
        inputs: &RendererInputs,
    ) -> Option<usize> {
        self.native_png_decode_bytes(id, None, inputs.asset_bytes.get(id).map(Arc::as_ref))
    }

    pub(super) fn native_png_decode_bytes(
        &self,
        id: &str,
        namespace: Option<blake3::Hash>,
        source: Option<&[u8]>,
    ) -> Option<usize> {
        self.native_role_png_decode_bytes(id, namespace, source, false, false)
    }

    pub(crate) fn native_data_png_decode_bytes(
        &self,
        id: &str,
        namespace: Option<blake3::Hash>,
        source: Option<&[u8]>,
    ) -> Option<usize> {
        self.native_role_png_decode_bytes(id, namespace, source, true, false)
    }

    pub(crate) fn native_emissive_png_decode_bytes(
        &self,
        id: &str,
        namespace: Option<blake3::Hash>,
        source: Option<&[u8]>,
    ) -> Option<usize> {
        self.native_role_png_decode_bytes(id, namespace, source, false, true)
    }

    fn native_role_png_decode_bytes(
        &self,
        id: &str,
        namespace: Option<blake3::Hash>,
        source: Option<&[u8]>,
        data: bool,
        emissive: bool,
    ) -> Option<usize> {
        let key = AssetKey {
            data,
            emissive,
            id: id.to_owned(),
            width: 0,
            height: 0,
            namespace,
        };
        (!self.entries.contains_key(&key))
            .then(|| Self::png_decoder_bytes_from_source(source, false))
    }

    fn png_decoder_bytes_from_source(source: Option<&[u8]>, indexed: bool) -> usize {
        let limits = rve_graphics::PngLimits::default();
        // This is only an upper-bound hint. The decoder independently validates framing,
        // dimensions and every CRC before committing any output allocation.
        let hinted = source.and_then(|bytes| {
            let header = bytes.get(..24)?;
            if header[..8] != *b"\x89PNG\r\n\x1a\n"
                || header[8..12] != 13u32.to_be_bytes()
                || header[12..16] != *b"IHDR"
            {
                return None;
            }
            let width = u32::from_be_bytes(header[16..20].try_into().ok()?);
            let height = u32::from_be_bytes(header[20..24].try_into().ok()?);
            let pixels = u64::from(width).checked_mul(u64::from(height))?;
            let rgba = usize::try_from(pixels.checked_mul(4)?).ok()?;
            rgba.checked_mul(2)?
                .checked_add(limits.max_decoder_bytes)?
                .checked_add(if indexed { 1024 } else { 0 })
        });
        // Oversized or malformed inputs cannot exceed the decoder's own hard allocation ceiling.
        hinted
            .unwrap_or(limits.max_allocation_bytes)
            .min(limits.max_allocation_bytes)
    }

    pub(super) fn eviction_generation(&self) -> u64 {
        self.eviction_generation
    }

    fn note_eviction(&mut self) {
        self.eviction_generation = self.eviction_generation.saturating_add(1);
    }

    #[cfg(test)]
    pub(super) fn evict_test_image(&mut self, id: &str) {
        self.evict_test_raster(id, 0, 0);
    }

    #[cfg(test)]
    pub(super) fn evict_test_raster(&mut self, id: &str, width: u32, height: u32) {
        let key = AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: id.into(),
            width,
            height,
        };
        let entry = self.entries.remove(&key).expect("test image is cached");
        self.bytes -= entry.image.pixels.capacity() * 16;
        self.note_eviction();
    }

    #[cfg(test)]
    pub(super) fn set_test_tick(&mut self, tick: u64) {
        self.tick = tick;
    }

    fn metadata_bytes(&self) -> usize {
        // Capacity-based conservative table model includes spare buckets/control storage.
        let tables = self
            .entries
            .capacity()
            .saturating_mul(std::mem::size_of::<(AssetKey, Entry)>() * 2)
            .saturating_add(
                self.indexed
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(String, IndexedEntry)>() * 2),
            );
        let linear = self.entries.iter().fold(0usize, |total, (key, entry)| {
            let bytes = key.id.capacity()
                + std::mem::size_of::<LinearImage>()
                + 2 * std::mem::size_of::<usize>();
            #[cfg(feature = "gpu")]
            let bytes = bytes
                + match &entry.image.key {
                    AssetUploadKey::Static(key) => key.id.capacity(),
                    AssetUploadKey::Clip { asset, .. } => asset.capacity(),
                };
            #[cfg(not(feature = "gpu"))]
            let _ = entry;
            total.saturating_add(bytes)
        });
        let indexed = self
            .indexed
            .keys()
            .fold(0usize, |total, id| total.saturating_add(id.capacity()));
        std::mem::size_of::<Self>()
            .saturating_add(tables)
            .saturating_add(linear)
            .saturating_add(indexed)
    }

    fn check_entry_capacity(&self) -> Result<(), RenderError> {
        let pinned = self.indexed.len()
            + self
                .entries
                .values()
                .filter(|entry| linear_image_has_external_handles(&entry.image))
                .count();
        if pinned >= MAX_ASSET_CACHE_ENTRIES {
            return Err(RenderError::ResourceLimit(
                "decoded asset cache entry count",
            ));
        }
        Ok(())
    }

    fn reserve_entry(&mut self, indexed: bool) -> Result<(), RenderError> {
        self.check_entry_capacity()?;
        while self.entries.len() + self.indexed.len() >= MAX_ASSET_CACHE_ENTRIES {
            let key = self
                .entries
                .iter()
                .filter(|(_, entry)| !linear_image_has_external_handles(&entry.image))
                .min_by_key(|(_, entry)| entry.age)
                .map(|(key, _)| key.clone())
                .ok_or(RenderError::ResourceLimit(
                    "decoded asset cache entry count",
                ))?;
            let removed = self
                .entries
                .remove(&key)
                .expect("selected asset cache entry");
            self.note_eviction();
            self.bytes -= removed.image.pixels.capacity() * 16;
        }
        // Allocate table growth fallibly before publishing the new cache entry.
        if indexed {
            self.indexed.try_reserve(1)
        } else {
            self.entries.try_reserve(1)
        }
        .map_err(|_| RenderError::ResourceLimit("decoded asset cache metadata allocation"))?;
        // New IDs are scene-validated to 128 bytes; allow both linear key copies and Arc bookkeeping.
        let new_entry = 256 + std::mem::size_of::<LinearImage>() + 2 * std::mem::size_of::<usize>();
        if self.metadata_bytes().saturating_add(new_entry) > MAX_ASSET_CACHE_METADATA_BYTES {
            return Err(RenderError::ResourceLimit(
                "decoded asset cache metadata bytes",
            ));
        }
        Ok(())
    }

    // No decoded asset or retained table allocation can be hidden in a pristine cache.
    pub(super) fn is_pristine(&self) -> bool {
        self.entries.capacity() == 0 && self.indexed.capacity() == 0 && self.bytes == 0
    }

    fn next_tick(&mut self) {
        if self.tick != u64::MAX {
            self.tick += 1;
            return;
        }
        // Rebase in place instead of evicting on wrap: preserve all images and
        // their LRU order without allocating or relying on a predicted access count.
        let count = self.entries.len();
        let mut ages = [0_u64; MAX_ASSET_CACHE_ENTRIES];
        if count > ages.len() {
            // This cannot occur through the bounded insertion API; retain safety if
            // an internal invariant is broken, even though old ties become indistinct.
            for entry in self.entries.values_mut() {
                entry.age = 0;
            }
            self.tick = 1;
            return;
        }
        for (slot, entry) in ages.iter_mut().zip(self.entries.values()) {
            *slot = entry.age;
        }
        let active = &mut ages[..count];
        active.sort_unstable();
        for entry in self.entries.values_mut() {
            entry.age = active.partition_point(|age| *age < entry.age) as u64 + 1;
        }
        // This access is newer than all rebased entries, including equal-age ties.
        self.tick = count as u64 + 1;
    }

    // Inspect admission without evicting: unvalidated asset input must not discard cache entries.
    fn check_reservation(&self, allocation: usize) -> Result<(), RenderError> {
        if allocation > MAX_DECODED_ASSET_BYTES {
            return Err(RenderError::ResourceLimit("single decoded asset bytes"));
        }
        if self.bytes.saturating_add(allocation) > MAX_DECODED_ASSET_BYTES {
            // Check the pinned floor first, so impossible admission does not discard useful entries.
            let pinned = self
                .indexed
                .values()
                .map(|entry| entry.bytes)
                .chain(
                    self.entries
                        .values()
                        .filter(|entry| linear_image_has_external_handles(&entry.image))
                        .map(|entry| entry.image.pixels.capacity() * 16),
                )
                .fold(0usize, usize::saturating_add);
            if pinned.saturating_add(allocation) > MAX_DECODED_ASSET_BYTES {
                return Err(RenderError::ResourceLimit(
                    "immutable indexed assets and decoded linear assets exceed the shared 256 MiB pool",
                ));
            }
        }
        Ok(())
    }

    fn reserve(&mut self, allocation: usize) -> Result<(), RenderError> {
        self.check_reservation(allocation)?;
        while self.bytes.saturating_add(allocation) > MAX_DECODED_ASSET_BYTES {
            let old_linear = self
                .entries
                .iter()
                // Dropping this Arc does not free an externally retained image.
                .filter(|(_, entry)| !linear_image_has_external_handles(&entry.image))
                .min_by_key(|(_, entry)| entry.age)
                .map(|(key, entry)| (key.clone(), entry.age));
            if let Some((key, _)) = old_linear {
                let entry = self.entries.remove(&key).expect("cached linear entry");
                self.note_eviction();
                self.bytes -= entry.image.pixels.capacity() * 16;
            } else {
                return Err(RenderError::ResourceLimit(
                    "immutable indexed assets and decoded linear assets exceed the shared 256 MiB pool",
                ));
            }
        }
        Ok(())
    }

    fn prepare_svg_miss(
        &mut self,
        bytes: &[u8],
        width: u32,
        height: u32,
        allocation: usize,
    ) -> Result<rve_graphics::PreparedSvgRaster, RenderError> {
        let prepared = rve_graphics::prepare_svg_raster(
            bytes,
            width,
            height,
            &rve_graphics::SvgLimits::default(),
        )
        .map_err(|error| RenderError::Asset(error.to_string()))?;
        // Only validated inputs can evict; release old planes before raster allocation.
        self.reserve(allocation)?;
        Ok(prepared)
    }

    pub fn get_indexed(
        &mut self,
        id: &str,
        inputs: &RendererInputs,
    ) -> Result<Arc<rve_graphics::IndexedRasterImage>, RenderError> {
        self.next_tick();
        if let Some(entry) = self.indexed.get(id) {
            return Ok(Arc::clone(&entry.image));
        }
        self.check_entry_capacity()?;
        let source = inputs
            .asset_bytes
            .get(id)
            .ok_or_else(|| RenderError::InputSnapshot(format!("missing indexed asset {id}")))?;
        // This header is only an allocation hint; the audited decoder still checks every CRC/chunk.
        // Reserve before decoding, and pin immutable indices so inactive scans never cause decode thrash.
        let header = source
            .get(..24)
            .filter(|header| {
                header[..8] == *b"\x89PNG\r\n\x1a\n"
                    && header[8..12] == 13u32.to_be_bytes()
                    && header[12..16] == *b"IHDR"
            })
            .ok_or_else(|| RenderError::Asset("indexed PNG header missing".into()))?;
        let width = u32::from_be_bytes(header[16..20].try_into().expect("checked width"));
        let height = u32::from_be_bytes(header[20..24].try_into().expect("checked height"));
        let count = u64::from(width) * u64::from(height);
        if count > rve_graphics::PngLimits::default().max_pixels {
            return Err(RenderError::ResourceLimit(
                "indexed PNG native pixel budget",
            ));
        }
        let hint = (count as usize)
            .checked_add(1024 + std::mem::size_of::<IndexedEntry>() + id.len() + 128)
            .ok_or(RenderError::ResourceLimit("indexed asset allocation hint"))?;
        self.reserve(hint)?;
        let image = rve_graphics::decode_indexed_png(source, &rve_graphics::PngLimits::default())
            .map_err(|error| RenderError::Asset(error.to_string()))?;
        let bytes = image
            .indices
            .capacity()
            .checked_add(image.palette.capacity() * 4)
            .and_then(|bytes| {
                bytes.checked_add(std::mem::size_of::<IndexedEntry>() + id.len() + 128)
            })
            .ok_or(RenderError::ResourceLimit("indexed asset bytes"))?;
        self.reserve(bytes)?;
        self.reserve_entry(true)?;
        let image = Arc::new(image);
        self.indexed.insert(
            id.to_owned(),
            IndexedEntry {
                image: Arc::clone(&image),
                bytes,
            },
        );
        self.bytes += bytes;
        Ok(image)
    }

    pub fn get(
        &mut self,
        scene: &Scene,
        content: &Content,
        inputs: &RendererInputs,
    ) -> Result<BorrowedLinearImage, RenderError> {
        self.get_with_prepared_svg(scene, content, inputs, None)
    }

    pub(super) fn get_with_prepared_svg(
        &mut self,
        scene: &Scene,
        content: &Content,
        inputs: &RendererInputs,
        prepared_svg: Option<rve_graphics::PreparedSvgRaster>,
    ) -> Result<BorrowedLinearImage, RenderError> {
        let (id, width, height, kind) = match content {
            Content::Svg {
                asset,
                width,
                height,
            } => (
                asset,
                dimension(*width)?,
                dimension(*height)?,
                RasterKind::Svg,
            ),
            Content::Image { asset, .. } | Content::ImageRegion { asset, .. } => {
                (asset, 0, 0, RasterKind::Png)
            }
            _ => {
                return Err(RenderError::Asset(
                    "content is not an SVG/PNG asset".to_owned(),
                ));
            }
        };
        self.get_raster(
            RasterAssets::project(scene, inputs),
            id,
            [width, height],
            kind,
            prepared_svg,
        )
    }

    // Native material bindings can reuse captured PNGs without inventing a 2D layer.
    // Keep admission and pinning identical to the existing image-content path.
    #[allow(dead_code)]
    pub(crate) fn get_png_by_id(
        &mut self,
        scene: &Scene,
        id: &str,
        inputs: &RendererInputs,
    ) -> Result<BorrowedLinearImage, RenderError> {
        self.get_native_png(RasterAssets::project(scene, inputs), id)
    }

    pub(super) fn get_native_png(
        &mut self,
        source: RasterAssets<'_>,
        id: &str,
    ) -> Result<BorrowedLinearImage, RenderError> {
        self.validate_native_source(source, id)?;
        self.get_raster(source, id, [0, 0], RasterKind::NativeOpaquePng, None)
    }

    pub(super) fn get_native_data_png(
        &mut self,
        source: RasterAssets<'_>,
        id: &str,
    ) -> Result<BorrowedLinearImage, RenderError> {
        self.validate_native_data_source(source, id)?;
        self.get_raster(source, id, [0, 0], RasterKind::NativeDataPng, None)
    }

    pub(super) fn get_native_emissive_png(
        &mut self,
        source: RasterAssets<'_>,
        id: &str,
    ) -> Result<BorrowedLinearImage, RenderError> {
        self.validate_native_emissive_source(source, id)?;
        self.get_raster(source, id, [0, 0], RasterKind::NativeEmissivePng, None)
    }

    // Read-only validation is also called before renderer target admission.
    pub(crate) fn validate_native_png_input(
        &self,
        scene: &Scene,
        id: &str,
        inputs: &RendererInputs,
    ) -> Result<(), RenderError> {
        self.validate_native_source(RasterAssets::project(scene, inputs), id)
    }

    pub(super) fn validate_native_source(
        &self,
        source: RasterAssets<'_>,
        id: &str,
    ) -> Result<(), RenderError> {
        self.validate_native_role_source(source, id, false, false)
    }

    pub(super) fn validate_native_data_source(
        &self,
        source: RasterAssets<'_>,
        id: &str,
    ) -> Result<(), RenderError> {
        self.validate_native_role_source(source, id, true, false)
    }

    pub(super) fn validate_native_emissive_source(
        &self,
        source: RasterAssets<'_>,
        id: &str,
    ) -> Result<(), RenderError> {
        self.validate_native_role_source(source, id, false, true)
    }

    fn validate_native_role_source(
        &self,
        source: RasterAssets<'_>,
        id: &str,
        data: bool,
        emissive: bool,
    ) -> Result<(), RenderError> {
        // Check the authored kind even on a cache hit before treating it as a PNG.
        let asset = source
            .declarations
            .iter()
            .find(|asset| asset.id == id)
            .ok_or_else(|| RenderError::Asset(format!("unknown asset {id}")))?;
        if asset.kind != rve_scene::AssetKind::Png {
            return Err(RenderError::Asset(format!("asset {id} is not a PNG")));
        }
        let bytes = source
            .bytes
            .get(id)
            .ok_or_else(|| RenderError::InputSnapshot(format!("missing asset {id}")))?;
        let key = AssetKey {
            data,
            emissive,
            namespace: source.namespace,
            id: id.to_owned(),
            width: 0,
            height: 0,
        };
        if let Some(entry) = self.entries.get(&key) {
            // Compare immutable captured contents, not just a scene-local ID or Arc address.
            if entry.png_source_hash != Some(blake3::hash(bytes)) {
                return Err(RenderError::InputSnapshot(format!(
                    "cached asset {id} belongs to a different snapshot"
                )));
            }
            // A 2D cache hit may contain transparency; reject without touching the LRU.
            if !data && !emissive && entry.image.pixels.iter().any(|pixel| pixel[3] != 1.0) {
                return Err(RenderError::Asset(
                    "native texture requires opaque PNG pixels".into(),
                ));
            }
        }
        // A checked IHDR hint rules out native dimensions before any decoder work.
        // The complete PNG, including CRC and actual dimensions, is validated on decode.
        let header = bytes
            .get(..24)
            .filter(|header| {
                header[..8] == *b"\x89PNG\r\n\x1a\n"
                    && header[8..12] == 13u32.to_be_bytes()
                    && header[12..16] == *b"IHDR"
            })
            .ok_or_else(|| RenderError::Asset("PNG header missing".into()))?;
        let width = u32::from_be_bytes(header[16..20].try_into().expect("checked PNG width"));
        let height = u32::from_be_bytes(header[20..24].try_into().expect("checked PNG height"));
        let axis = crate::scene3d::texture::MAX_TEXTURE_AXIS_3D;
        if width == 0
            || height == 0
            || width > axis
            || height > axis
            || u64::from(width) * u64::from(height) > crate::scene3d::texture::MAX_TEXTURE_PIXELS_3D
        {
            return Err(RenderError::Asset(
                "native texture dimensions exceed bounds".into(),
            ));
        }
        Ok(())
    }

    fn get_raster(
        &mut self,
        source: RasterAssets<'_>,
        id: &str,
        size: [u32; 2],
        kind: RasterKind,
        prepared_svg: Option<rve_graphics::PreparedSvgRaster>,
    ) -> Result<BorrowedLinearImage, RenderError> {
        let [width, height] = size;
        let key = AssetKey {
            data: kind == RasterKind::NativeDataPng,
            emissive: kind == RasterKind::NativeEmissivePng,
            namespace: source.namespace,
            id: id.to_owned(),
            width,
            height,
        };
        self.next_tick();
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.age = self.tick;
            return Ok(BorrowedLinearImage(Arc::clone(&entry.image)));
        }
        self.check_entry_capacity()?;
        if !source.declarations.iter().any(|asset| asset.id == id) {
            return Err(RenderError::Asset(format!("unknown asset {id}")));
        }
        let bytes = source
            .bytes
            .get(id)
            .ok_or_else(|| RenderError::InputSnapshot(format!("missing asset {id}")))?;
        // Reject impossible pinned-pool admissions before decoder output is allocated.
        // This is read-only: malformed input must not evict a useful cached image.
        // PNG dimensions are a hint; the audited decoder still validates the stream below.
        let (expected_width, expected_height) = if kind == RasterKind::Svg {
            (width, height)
        } else {
            let header = bytes
                .get(..24)
                .filter(|header| {
                    header[..8] == *b"\x89PNG\r\n\x1a\n"
                        && header[8..12] == 13u32.to_be_bytes()
                        && header[12..16] == *b"IHDR"
                })
                .ok_or_else(|| RenderError::Asset("PNG header missing".into()))?;
            (
                u32::from_be_bytes(header[16..20].try_into().expect("checked PNG width")),
                u32::from_be_bytes(header[20..24].try_into().expect("checked PNG height")),
            )
        };
        let expected_count = u64::from(expected_width) * u64::from(expected_height);
        let expected_allocation = usize::try_from(expected_count)
            .ok()
            .and_then(|count| count.checked_mul(16))
            .filter(|_| expected_count != 0)
            .ok_or(RenderError::ResourceLimit(
                "decoded linear asset dimensions",
            ))?;
        self.check_reservation(expected_allocation)?;
        // Asset parsers see only captured bytes; SVG external resolution and PNG color claims are bounded there.
        let mut svg_surface_bytes = 0;
        let raster = if kind == RasterKind::Svg {
            let prepared = match prepared_svg {
                Some(prepared) => {
                    // Validated surfaces enter only after renderer admission; preserve pool bounds.
                    self.reserve(expected_allocation)?;
                    prepared
                }
                None => self.prepare_svg_miss(bytes, width, height, expected_allocation)?,
            };
            svg_surface_bytes = prepared.modeled_surface_bytes();
            prepared
                .render()
                .map_err(|error| RenderError::Asset(error.to_string()))?
        } else if matches!(
            kind,
            RasterKind::NativeDataPng | RasterKind::NativeEmissivePng
        ) {
            // Straight bytes preserve RGB even when the PNG alpha channel is zero.
            rve_graphics::rasterize_png_data(bytes, &rve_graphics::PngLimits::default())
                .map_err(|error| RenderError::Asset(error.to_string()))?
        } else {
            rve_graphics::rasterize_png(bytes, &rve_graphics::PngLimits::default())
                .map_err(|error| RenderError::Asset(error.to_string()))?
        };
        if raster.width != expected_width || raster.height != expected_height {
            return Err(RenderError::Asset(
                "decoded asset dimensions mismatch".into(),
            ));
        }
        let count = (raster.width as usize)
            .checked_mul(raster.height as usize)
            .ok_or(RenderError::ResourceLimit("decoded asset pixels"))?;
        let allocation = count
            .checked_mul(16)
            .ok_or(RenderError::ResourceLimit("decoded linear asset bytes"))?;
        if count.checked_mul(4) != Some(raster.rgba.len()) {
            return Err(RenderError::Asset(
                "decoded asset byte count mismatch".into(),
            ));
        }
        // Check native opacity while decoded bytes are staged, before any cache eviction/publication.
        if kind == RasterKind::NativeOpaquePng
            && raster.rgba.chunks_exact(4).any(|pixel| pixel[3] != 255)
        {
            return Err(RenderError::Asset(
                "native texture requires opaque PNG pixels".into(),
            ));
        }
        if allocation > MAX_DECODED_ASSET_BYTES {
            return Err(RenderError::ResourceLimit(
                "single decoded linear asset bytes",
            ));
        }
        self.reserve(allocation)?;
        self.reserve_entry(false)?;
        // Allocate fallibly after the initial cache reservation; never retain a partial image.
        let mut pixels = Vec::<[f32; 4]>::new();
        pixels
            .try_reserve_exact(count)
            .map_err(|_| RenderError::ResourceLimit("decoded linear asset allocation"))?;
        // Account for the vector's actual capacity, not just the requested pixel count.
        let retained = pixels
            .capacity()
            .checked_mul(std::mem::size_of::<[f32; 4]>())
            .ok_or(RenderError::ResourceLimit("decoded linear asset capacity"))?;
        self.reserve(retained)?;
        for pixel in raster.rgba.chunks_exact(4) {
            let channels = [
                f32::from(pixel[0]) / 255.0,
                f32::from(pixel[1]) / 255.0,
                f32::from(pixel[2]) / 255.0,
                f32::from(pixel[3]) / 255.0,
            ];
            pixels.push(if kind == RasterKind::NativeDataPng {
                // Data maps are linear; alpha is not part of the sampled parameters.
                [channels[0], channels[1], channels[2], 1.0]
            } else if kind == RasterKind::NativeEmissivePng {
                [
                    crate::srgb_to_linear(channels[0]),
                    crate::srgb_to_linear(channels[1]),
                    crate::srgb_to_linear(channels[2]),
                    1.0,
                ]
            } else {
                premultiply_srgb(channels)
            });
        }
        let image = Arc::new(LinearImage {
            #[cfg(feature = "gpu")]
            key: AssetUploadKey::Static(key.clone()),
            width: raster.width,
            height: raster.height,
            pixels,
            svg_surface_bytes,
        });
        self.entries.insert(
            key,
            Entry {
                image: Arc::clone(&image),
                age: self.tick,
                png_source_hash: (kind != RasterKind::Svg).then(|| blake3::hash(bytes)),
            },
        );
        self.bytes += retained;
        Ok(BorrowedLinearImage(image))
    }
}

pub(super) fn dimension(value: f64) -> Result<u32, RenderError> {
    if !value.is_finite() || value <= 0.0 || value.ceil() > 16_384.0 {
        return Err(RenderError::ResourceLimit("SVG local raster dimensions"));
    }
    Ok(value.ceil() as u32)
}

#[cfg(test)]
mod indexed_cache_tests {
    use super::*;

    #[test]
    fn invalid_native_png_cannot_evict_a_full_unpinned_cache() {
        let mut cache = AssetCache::default();
        let old = AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: "old".into(),
            width: 1,
            height: 1,
        };
        // Reserve virtual capacity like the existing eviction test without touching every pixel page.
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(MAX_DECODED_ASSET_BYTES / 16)
            .unwrap();
        cache.bytes = pixels.capacity() * 16;
        cache.entries.insert(
            old.clone(),
            Entry {
                image: Arc::new(LinearImage {
                    #[cfg(feature = "gpu")]
                    key: AssetUploadKey::Static(old.clone()),
                    width: 1,
                    height: 1,
                    pixels,
                    svg_surface_bytes: 0,
                }),
                age: 0,
                png_source_hash: None,
            },
        );
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"native PNG eviction","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"layers":[],
            "assets":[{"id":"texture","path":"texture.png","kind":"png"}]
        }))
        .unwrap();
        let mut encoded = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut encoded, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[255, 0, 0, 128]).unwrap();
            writer.finish().unwrap();
        }
        let mut inputs = RendererInputs::default();
        inputs
            .asset_bytes
            .insert("texture".into(), Arc::from(encoded.clone()));
        let generation = cache.eviction_generation();
        assert!(cache.get_png_by_id(&scene, "texture", &inputs).is_err());
        assert!(cache.entries.contains_key(&old));
        assert_eq!(cache.eviction_generation(), generation);
        // A broken IHDR checksum passes the header hint but must not evict during decode.
        encoded[29] ^= 1;
        inputs
            .asset_bytes
            .insert("texture".into(), Arc::from(encoded));
        assert!(cache.get_png_by_id(&scene, "texture", &inputs).is_err());
        assert!(cache.entries.contains_key(&old));
        assert_eq!(cache.eviction_generation(), generation);
    }

    #[test]
    fn png_decode_prediction_keeps_warm_entry_across_clock_rebase() {
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"PNG wrap","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"assets":[{"id":"art","path":"art.png","kind":"png"}],"layers":[]
        }))
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs.asset_bytes.insert(
            "art".into(),
            Arc::from(&include_bytes!("../../../examples/collage-cutout/assets/cutout-a.png")[..]),
        );
        let content = Content::Image {
            asset: "art".into(),
            width: 16.0,
            height: 16.0,
        };
        let mut cache = AssetCache::default();
        assert!(cache.needs_png_decode(&content));
        drop(cache.get(&scene, &content, &inputs).unwrap());
        assert!(!cache.needs_png_decode(&content));
        // A clock rebase preserves the warm entry rather than triggering a decode.
        cache.tick = u64::MAX;
        assert!(!cache.needs_png_decode(&content));
        let generation = cache.eviction_generation();
        let image = cache.get(&scene, &content, &inputs).unwrap();
        assert_eq!(cache.tick, 2);
        assert_eq!(cache.eviction_generation(), generation);
        assert!(image.width > 0);
        assert!(!cache.needs_png_decode(&content));
    }

    #[test]
    fn clock_rebase_preserves_lru_ties_pins_indexed_and_next_eviction() {
        let mut rgba = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut rgba, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[10, 20, 30, 255])
                .unwrap();
        }
        let mut indexed = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut indexed, 1, 1);
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_palette(vec![10, 20, 30]);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[0])
                .unwrap();
        }
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"rebase LRU","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"layers":[],
            "assets":[{"id":"a","path":"a.png","kind":"png"},
                      {"id":"b","path":"b.png","kind":"png"},
                      {"id":"c","path":"c.png","kind":"png"},
                      {"id":"d","path":"d.png","kind":"png"}]
        }))
        .unwrap();
        let mut inputs = RendererInputs::default();
        let rgba: Arc<[u8]> = Arc::from(rgba);
        for id in ["a", "b", "c", "d"] {
            inputs.asset_bytes.insert(id.into(), Arc::clone(&rgba));
        }
        inputs
            .asset_bytes
            .insert("index".into(), Arc::from(indexed));
        let content = |id: &str| Content::Image {
            asset: id.into(),
            width: 1.0,
            height: 1.0,
        };
        let key = |id: &str| AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: id.into(),
            width: 0,
            height: 0,
        };
        let mut cache = AssetCache::default();
        let pinned_index = cache.get_indexed("index", &inputs).unwrap();
        drop(cache.get(&scene, &content("a"), &inputs).unwrap());
        drop(cache.get(&scene, &content("b"), &inputs).unwrap());
        let pinned_image = cache.get(&scene, &content("c"), &inputs).unwrap();
        drop(cache.get(&scene, &content("d"), &inputs).unwrap());
        // Preserve an equal-age tie as well as strict order across the rebase.
        let b_age = cache.entries[&key("b")].age;
        cache.entries.get_mut(&key("c")).unwrap().age = b_age;
        let before_bytes = cache.bytes;
        let before_generation = cache.eviction_generation();
        cache.tick = u64::MAX;
        assert!(Arc::ptr_eq(
            &pinned_index,
            &cache.get_indexed("index", &inputs).unwrap()
        ));
        assert_eq!(cache.eviction_generation(), before_generation);
        assert_eq!(cache.bytes, before_bytes);
        assert_eq!(cache.entries.len(), 4);
        assert!(cache.entries[&key("a")].age < cache.entries[&key("b")].age);
        assert_eq!(cache.entries[&key("b")].age, cache.entries[&key("c")].age);
        assert!(cache.entries[&key("c")].age < cache.entries[&key("d")].age);
        assert!(Arc::ptr_eq(
            &pinned_image.0,
            &cache.entries[&key("c")].image
        ));
        let indexed_bytes = cache.indexed["index"].bytes;
        let retained_linear = cache.entries[&key("b")].image.pixels.capacity() * 16 * 3;
        // Real pressure after rebasing still evicts only the oldest unborrowed entry.
        cache
            .reserve(MAX_DECODED_ASSET_BYTES - indexed_bytes - retained_linear)
            .unwrap();
        assert!(!cache.entries.contains_key(&key("a")));
        assert!(
            cache.entries.contains_key(&key("b"))
                && cache.entries.contains_key(&key("c"))
                && cache.entries.contains_key(&key("d"))
        );
        assert_eq!(cache.eviction_generation(), before_generation + 1);
    }

    #[test]
    fn png_preparation_hint_bounds_uhd_and_malformed_headers() {
        let content = Content::Image {
            asset: "art".into(),
            width: 16.0,
            height: 16.0,
        };
        let cache = AssetCache::default();
        let mut inputs = RendererInputs::default();
        let limits = rve_graphics::PngLimits::default();
        assert_eq!(
            cache.png_preparation_bytes(&content, &inputs),
            Some(limits.max_allocation_bytes)
        );
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        header.extend_from_slice(&3840u32.to_be_bytes());
        header.extend_from_slice(&2160u32.to_be_bytes());
        inputs
            .asset_bytes
            .insert("art".into(), Arc::from(header.clone()));
        assert_eq!(
            cache.png_preparation_bytes(&content, &inputs),
            Some(3840 * 2160 * 8 + limits.max_decoder_bytes)
        );
        // Bad framing and overflowing dimensions use the decoder's hard ceiling, never a small hint.
        header[0] = 0;
        inputs
            .asset_bytes
            .insert("art".into(), Arc::from(header.clone()));
        assert_eq!(
            cache.png_preparation_bytes(&content, &inputs),
            Some(limits.max_allocation_bytes)
        );
        header[0] = 137;
        header[16..24].fill(255);
        inputs.asset_bytes.insert("art".into(), Arc::from(header));
        assert_eq!(
            cache.png_preparation_bytes(&content, &inputs),
            Some(limits.max_allocation_bytes)
        );
    }

    #[test]
    fn many_small_svg_variants_bound_metadata_and_respect_borrowed_entry_floor() {
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"entry budget","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"layers":[],
            "assets":[{"id":"art","path":"art.svg","kind":"svg"}]
        }))
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs.asset_bytes.insert(
            "art".into(),
            Arc::from(&b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>"[..]),
        );
        let content = |width: usize| Content::Svg {
            asset: "art".into(),
            width: width as f64,
            height: 1.0,
        };
        let mut cache = AssetCache::default();
        let borrowed: Vec<_> = (1..=MAX_ASSET_CACHE_ENTRIES)
            .map(|width| cache.get(&scene, &content(width), &inputs).unwrap())
            .collect();
        assert_eq!(cache.entries.len(), MAX_ASSET_CACHE_ENTRIES);
        assert!(cache.metadata_bytes() <= MAX_ASSET_CACHE_METADATA_BYTES);
        let bytes = cache.bytes;
        // The pinned entry floor rejects a new variant before even attempting its malformed input.
        let mut invalid = inputs.clone();
        invalid
            .asset_bytes
            .insert("art".into(), Arc::from(&b"invalid SVG"[..]));
        assert!(matches!(
            cache.get(&scene, &content(MAX_ASSET_CACHE_ENTRIES + 1), &invalid),
            Err(RenderError::ResourceLimit(
                "decoded asset cache entry count"
            ))
        ));
        assert_eq!(cache.bytes, bytes);
        drop(borrowed);
        // Once eviction can happen, malformed input still leaves existing variants intact.
        assert!(matches!(
            cache.get(&scene, &content(MAX_ASSET_CACHE_ENTRIES + 1), &invalid),
            Err(RenderError::Asset(_))
        ));
        assert_eq!(cache.entries.len(), MAX_ASSET_CACHE_ENTRIES);
        cache
            .get(&scene, &content(MAX_ASSET_CACHE_ENTRIES + 1), &inputs)
            .unwrap();
        assert_eq!(cache.entries.len(), MAX_ASSET_CACHE_ENTRIES);
        assert!(!cache.entries.contains_key(&AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: "art".into(),
            width: 1,
            height: 1
        }));
        assert!(cache.metadata_bytes() <= MAX_ASSET_CACHE_METADATA_BYTES);
        assert_eq!(
            cache.bytes,
            cache
                .entries
                .values()
                .map(|entry| entry.image.pixels.capacity() * 16)
                .sum::<usize>()
        );
    }

    #[test]
    fn svg_validation_precedes_eviction_and_eviction_precedes_raster() {
        let mut cache = AssetCache::default();
        let key = AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: "old".into(),
            width: 1,
            height: 1,
        };
        // Reserve virtual capacity without populating a 256 MiB fixture's pixel pages.
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(MAX_DECODED_ASSET_BYTES / 16)
            .unwrap();
        cache.bytes = pixels.capacity() * 16;
        cache.entries.insert(
            key.clone(),
            Entry {
                image: Arc::new(LinearImage {
                    #[cfg(feature = "gpu")]
                    key: AssetUploadKey::Static(key.clone()),
                    width: 1,
                    height: 1,
                    pixels,
                    svg_surface_bytes: 0,
                }),
                age: 0,
                png_source_hash: None,
            },
        );
        assert!(cache.prepare_svg_miss(b"invalid SVG", 2, 2, 64).is_err());
        assert!(cache.entries.contains_key(&key));
        let prepared = cache.prepare_svg_miss(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='2' height='2'><rect width='2' height='2' fill='red'/></svg>",
            2, 2, 64,
        ).unwrap();
        // Observe the point between validation and rasterization, not just final cache state.
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
        assert_eq!(prepared.render().unwrap().rgba, [255, 0, 0, 255].repeat(4));
    }

    #[test]
    fn borrowed_linear_image_stays_accounted_across_eviction_and_tick_wrap() {
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[10, 20, 30, 255])
                .unwrap();
        }
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"borrowed image","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"layers":[],
            "assets":[{"id":"image","path":"image.png","kind":"png"}]
        }))
        .unwrap();
        let content: Content = serde_json::from_value(
            serde_json::json!({"type":"image","asset":"image","width":1,"height":1}),
        )
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs
            .asset_bytes
            .insert("image".into(), Arc::from(png_bytes));
        let mut cache = AssetCache::default();
        let original = cache.get(&scene, &content, &inputs).unwrap();
        let bytes = original.pixels.capacity() * 16;
        assert_eq!(cache.bytes, bytes);
        // A different request cannot make room by forgetting an image still in use.
        assert!(matches!(
            cache.reserve(MAX_DECODED_ASSET_BYTES),
            Err(RenderError::ResourceLimit(_))
        ));
        assert_eq!(cache.bytes, bytes);
        cache.tick = u64::MAX;
        let same = cache.get(&scene, &content, &inputs).unwrap();
        assert!(Arc::ptr_eq(&original.0, &same.0));
        assert_eq!(cache.bytes, bytes);
        drop(original);
        drop(same);
        cache.reserve(MAX_DECODED_ASSET_BYTES).unwrap();
        assert_eq!(cache.bytes, 0);
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn borrowed_svg_size_preserves_other_size_lru_and_indexed_budget() {
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"svg sizes","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"layers":[],
            "assets":[{"id":"image","path":"image.svg","kind":"svg"}]
        }))
        .unwrap();
        let content = |size| -> Content {
            serde_json::from_value(
                serde_json::json!({"type":"svg","asset":"image","width":size,"height":size}),
            )
            .unwrap()
        };
        let mut inputs = RendererInputs::default();
        inputs.asset_bytes.insert("image".into(), Arc::from(&b"<svg xmlns='http://www.w3.org/2000/svg' width='3' height='3'><rect width='3' height='3' fill='red'/></svg>"[..]));
        let mut indexed_png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut indexed_png, 1, 1);
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_palette(vec![10, 20, 30]);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[0])
                .unwrap();
        }
        inputs
            .asset_bytes
            .insert("native".into(), Arc::from(indexed_png));
        let mut cache = AssetCache::default();
        let indexed = cache.get_indexed("native", &inputs).unwrap();
        let first = cache.get(&scene, &content(2), &inputs).unwrap();
        let other = cache.get(&scene, &content(3), &inputs).unwrap();
        let first_size = first.pixels.capacity() * 16;
        let indexed_size = cache.indexed["native"].bytes;
        drop(other);
        // Impossible admission preserves the unrelated evictable entry as well.
        assert!(cache.reserve(MAX_DECODED_ASSET_BYTES).is_err());
        assert_eq!(cache.entries.len(), 2);
        // Only the unborrowed second size is eligible when reserving all other space.
        cache
            .reserve(MAX_DECODED_ASSET_BYTES - first_size - indexed_size)
            .unwrap();
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, first_size + indexed_size);
        assert!(Arc::ptr_eq(
            &first.0,
            &cache.get(&scene, &content(2), &inputs).unwrap().0
        ));
        assert!(Arc::ptr_eq(
            &indexed,
            &cache.get_indexed("native", &inputs).unwrap()
        ));
        // Tick rollover must keep both borrowed linear and pinned indexed data.
        cache.tick = u64::MAX;
        cache.next_tick();
        assert_eq!(cache.bytes, first_size + indexed_size);
        assert!(cache.reserve(MAX_DECODED_ASSET_BYTES).is_err());
        let newest = cache.get(&scene, &content(3), &inputs).unwrap();
        let newest_size = newest.pixels.capacity() * 16;
        drop(first);
        drop(newest);
        // Released pre-wrap entries are older than an image loaded after rollover.
        cache
            .reserve(MAX_DECODED_ASSET_BYTES - indexed_size - newest_size)
            .unwrap();
        assert_eq!(cache.bytes, indexed_size + newest_size);
        assert!(cache.entries.contains_key(&AssetKey {
            data: false,
            emissive: false,
            namespace: None,
            id: "image".into(),
            width: 3,
            height: 3,
        }));
        assert!(Arc::ptr_eq(
            &indexed,
            &cache.get_indexed("native", &inputs).unwrap()
        ));
    }

    #[test]
    fn pinned_cache_rejects_png_and_svg_before_rasterization() {
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"decode admission","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"layers":[],
            "assets":[{"id":"small","path":"small.svg","kind":"svg"},
                      {"id":"large_svg","path":"large.svg","kind":"svg"},
                      {"id":"large_png","path":"large.png","kind":"png"}]
        }))
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs.asset_bytes.insert(
            "small".into(),
            Arc::from(&b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>"[..]),
        );
        // Invalid payloads distinguish early memory admission from a decoder error.
        inputs
            .asset_bytes
            .insert("large_svg".into(), Arc::from(&b"invalid SVG"[..]));
        let mut png_header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png_header.extend_from_slice(&4096u32.to_be_bytes());
        png_header.extend_from_slice(&4096u32.to_be_bytes());
        inputs
            .asset_bytes
            .insert("large_png".into(), Arc::from(png_header));
        let small: Content = serde_json::from_value(serde_json::json!({
            "type":"svg","asset":"small","width":1,"height":1
        }))
        .unwrap();
        let mut cache = AssetCache::default();
        let borrowed = cache.get(&scene, &small, &inputs).unwrap();
        let retained = cache.bytes;
        let original_pointer = Arc::as_ptr(&borrowed.0);
        for content in [
            serde_json::json!({"type":"svg","asset":"large_svg","width":4096,"height":4096}),
            serde_json::json!({"type":"image","asset":"large_png","width":4096,"height":4096}),
        ] {
            let content: Content = serde_json::from_value(content).unwrap();
            assert!(matches!(
                cache.get(&scene, &content, &inputs),
                Err(RenderError::ResourceLimit(_))
            ));
            assert_eq!(cache.bytes, retained);
            assert_eq!(cache.entries.len(), 1);
        }
        // Once eviction is possible, malformed payloads still preserve the cached entry.
        drop(borrowed);
        for content in [
            serde_json::json!({"type":"svg","asset":"large_svg","width":4096,"height":4096}),
            serde_json::json!({"type":"image","asset":"large_png","width":4096,"height":4096}),
        ] {
            let content: Content = serde_json::from_value(content).unwrap();
            assert!(matches!(
                cache.get(&scene, &content, &inputs),
                Err(RenderError::Asset(_))
            ));
            assert_eq!(cache.bytes, retained);
            assert_eq!(cache.entries.len(), 1);
        }
        let borrowed = cache.get(&scene, &small, &inputs).unwrap();
        assert_eq!(Arc::as_ptr(&borrowed.0), original_pointer);
        // The original cache entry remains usable after rejected admissions.
        assert!(Arc::ptr_eq(
            &borrowed.0,
            &cache.get(&scene, &small, &inputs).unwrap().0
        ));
    }

    #[test]
    fn retained_empty_table_is_not_a_pristine_asset_pool() {
        let mut cache = AssetCache::default();
        assert!(cache.is_pristine());
        // An emptied table can still own buckets and must keep the conservative reserve.
        cache.indexed.reserve(1);
        assert!(!cache.is_pristine());
        cache.indexed.clear();
        assert!(!cache.is_pristine());
    }

    #[test]
    fn missing_svg_png_and_indexed_inputs_do_not_populate_asset_pool() {
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":2,"name":"missing assets","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"layers":[],
            "assets":[{"id":"png","path":"x.png","kind":"png"},
                      {"id":"svg","path":"x.svg","kind":"svg"}]
        }))
        .unwrap();
        let mut cache = AssetCache::default();
        let missing = RendererInputs::default();
        for content in [
            serde_json::json!({"type":"image","asset":"png","width":1,"height":1}),
            serde_json::json!({"type":"svg","asset":"svg","width":1,"height":1}),
        ] {
            let content: Content = serde_json::from_value(content).unwrap();
            assert!(cache.get(&scene, &content, &missing).is_err());
            assert!(cache.is_pristine());
        }
        // Indexed image preflight likewise requires snapshot bytes before allocating.
        assert!(cache.get_indexed("png", &missing).is_err());
        assert!(cache.is_pristine());
    }

    #[test]
    fn immutable_indices_survive_lru_pressure_and_tick_wrap_without_redecoding() {
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, 1, 1);
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_palette(vec![10, 20, 30]);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[0])
                .unwrap();
        }
        let mut inputs = RendererInputs::default();
        inputs
            .asset_bytes
            .insert("native".into(), Arc::from(png_bytes));
        let mut cache = AssetCache::default();
        let first = cache.get_indexed("native", &inputs).unwrap();
        // A full-size replacement cannot evict pinned source indices to make room.
        assert!(matches!(
            cache.reserve(MAX_DECODED_ASSET_BYTES),
            Err(RenderError::ResourceLimit(_))
        ));
        cache.tick = u64::MAX;
        let second = cache.get_indexed("native", &inputs).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.bytes, cache.indexed["native"].bytes);
        assert!(cache.bytes <= MAX_DECODED_ASSET_BYTES);
    }
}

// Borrowed float surfaces use exactly the decoded-image sampler without an intermediate sRGB encode.
#[allow(clippy::too_many_arguments)]
pub(super) fn sample_pixels(
    pixels: &[[f32; 4]],
    image_width: u32,
    image_height: u32,
    local_x: f64,
    local_y: f64,
    width: f64,
    height: f64,
    footprint: [f64; 2],
) -> [f32; 4] {
    let coverage =
        axis_coverage(local_x, width, footprint[0]) * axis_coverage(local_y, height, footprint[1]);
    if coverage <= 0.0 || !coverage.is_finite() {
        return [0.0; 4];
    }
    let x = (local_x / width * f64::from(image_width) - 0.5).clamp(0.0, f64::from(image_width - 1));
    let y =
        (local_y / height * f64::from(image_height) - 0.5).clamp(0.0, f64::from(image_height - 1));
    let x0 = x.floor() as i64;
    let y0 = y.floor() as i64;
    let fx = (x - x0 as f64) as f32;
    let fy = (y - y0 as f64) as f32;
    let mut result = [0.0; 4];
    // Clamp image texels at the rectangle edge; geometric coverage handles the outer antialias fringe.
    for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
        for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
            let (px, py) = (
                (x0 + dx).min(i64::from(image_width) - 1),
                (y0 + dy).min(i64::from(image_height) - 1),
            );
            if px >= 0 && py >= 0 && px < i64::from(image_width) && py < i64::from(image_height) {
                let pixel = pixels[py as usize * image_width as usize + px as usize];
                for channel in 0..4 {
                    result[channel] += pixel[channel] * wx * wy;
                }
            }
        }
    }
    result.map(|channel| channel * coverage as f32)
}

// Index lookup stays native; an indexed image is never expanded to a CPU-rendered GPU asset.
#[allow(clippy::too_many_arguments)]
pub(super) fn sample_raster(
    raster: &crate::pixel::PreparedRaster,
    pixels: &[[f32; 4]],
    point: [u32; 2],
    local: [f64; 2],
    extent: [f64; 2],
    footprint: [f64; 2],
) -> [f32; 4] {
    let [width, height] = raster.native;
    if let Some(region) = raster.region {
        // The region only changes source mapping and one geometric coverage, never the decoded PNG.
        let crate::pixel::PreparedImageRegion::Window {
            source,
            destination,
        } = region
        else {
            return [0.0; 4];
        };
        let position = [local[0] - destination[0], local[1] - destination[1]];
        let coverage = axis_coverage(position[0], destination[2], footprint[0])
            * axis_coverage(position[1], destination[3], footprint[1]);
        if coverage <= 0.0 || !coverage.is_finite() {
            return [0.0; 4];
        }
        let source_x = source[0] + position[0] / destination[2] * source[2];
        let source_y = source[1] + position[1] / destination[3] * source[3];
        // A fringe sample can overflow beyond the source window; infinity still clamps to the image edge.
        if source_x.is_nan() || source_y.is_nan() {
            return [0.0; 4];
        }
        if raster.filter == rve_scene::RasterFilter::Nearest {
            let x = source_x.floor().clamp(0.0, f64::from(width - 1)) as usize;
            let y = source_y.floor().clamp(0.0, f64::from(height - 1)) as usize;
            return pixels[y * width as usize + x].map(|value| value * coverage as f32);
        }
        // Interpolation may read neighbors outside the requested source window, but never outside the image.
        let x = (source_x - 0.5).clamp(0.0, f64::from(width - 1));
        let y = (source_y - 0.5).clamp(0.0, f64::from(height - 1));
        let x0 = x.floor() as u32;
        let y0 = y.floor() as u32;
        let fx = (x - f64::from(x0)) as f32;
        let fy = (y - f64::from(y0)) as f32;
        let mut result = [0.0; 4];
        for (px, weight_x) in [(x0, 1.0 - fx), ((x0 + 1).min(width - 1), fx)] {
            for (py, weight_y) in [(y0, 1.0 - fy), ((y0 + 1).min(height - 1), fy)] {
                let pixel = pixels[py as usize * width as usize + px as usize];
                for (out, value) in result.iter_mut().zip(pixel) {
                    *out += value * weight_x * weight_y;
                }
            }
        }
        return result.map(|value| value * coverage as f32);
    }
    let lookup = |x: u32, y: u32| {
        let index = y as usize * width as usize + x as usize;
        if let Some(image) = &raster.indexed {
            raster
                .palette
                .as_ref()
                .expect("prepared indexed palette")
                .entries[usize::from(image.indices[index])]
            .linear
        } else {
            pixels[index]
        }
    };
    if let Some(map) = raster.strict {
        return map
            .texel(point, raster.native)
            .map_or([0.0; 4], |[x, y]| lookup(x, y));
    }
    if raster.indexed.is_none() && raster.filter == rve_scene::RasterFilter::Bilinear {
        return sample_pixels(
            pixels, width, height, local[0], local[1], extent[0], extent[1], footprint,
        );
    }
    let coverage = axis_coverage(local[0], extent[0], footprint[0])
        * axis_coverage(local[1], extent[1], footprint[1]);
    if coverage <= 0.0 || !coverage.is_finite() {
        return [0.0; 4];
    }
    if raster.filter == rve_scene::RasterFilter::Nearest {
        let x = (local[0] / extent[0] * f64::from(width))
            .floor()
            .clamp(0.0, f64::from(width - 1)) as u32;
        let y = (local[1] / extent[1] * f64::from(height))
            .floor()
            .clamp(0.0, f64::from(height - 1)) as u32;
        return lookup(x, y).map(|value| value * coverage as f32);
    }
    let x = (local[0] / extent[0] * f64::from(width) - 0.5).clamp(0.0, f64::from(width - 1));
    let y = (local[1] / extent[1] * f64::from(height) - 0.5).clamp(0.0, f64::from(height - 1));
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let fx = (x - f64::from(x0)) as f32;
    let fy = (y - f64::from(y0)) as f32;
    let mut result = [0.0; 4];
    for (px, weight_x) in [(x0, 1.0 - fx), ((x0 + 1).min(width - 1), fx)] {
        for (py, weight_y) in [(y0, 1.0 - fy), ((y0 + 1).min(height - 1), fy)] {
            for (out, value) in result.iter_mut().zip(lookup(px, py)) {
                *out += value * weight_x * weight_y;
            }
        }
    }
    result.map(|value| value * coverage as f32)
}

fn axis_coverage(position: f64, extent: f64, half: f64) -> f64 {
    if !position.is_finite() {
        return 0.0;
    }
    if half <= 0.0 {
        return if position >= 0.0 && position < extent {
            1.0
        } else {
            0.0
        };
    }
    (((position + half).min(extent) - (position - half).max(0.0)).max(0.0) / (2.0 * half))
        .clamp(0.0, 1.0)
}

// Reference implementation for the cached variant's bit-identity test and feature-gated callers.
#[allow(dead_code)]
pub(super) fn gradient(gradient: Option<&Gradient>, x: f64, y: f64) -> [f32; 4] {
    let Some(gradient) = gradient else {
        return [1.0; 4];
    };
    let encoded_srgb = matches!(gradient, Gradient::LinearSrgb { .. });
    let (position, stops) = match gradient {
        Gradient::Linear { start, end, stops } | Gradient::LinearSrgb { start, end, stops } => {
            let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
            let length = dx.hypot(dy);
            (
                ((x - start[0]) * (dx / length) + (y - start[1]) * (dy / length)) / length,
                stops,
            )
        }
        Gradient::Radial {
            center,
            radius,
            stops,
        } => (((x - center[0]).hypot(y - center[1])) / radius, stops),
    };
    if position <= stops[0].offset {
        return premultiply_srgb(stops[0].color);
    }
    // Equality returns the first stop at a hard boundary; the last controls positions after it.
    for pair in stops.windows(2) {
        if position <= pair[1].offset {
            let t = ((position - pair[0].offset) / (pair[1].offset - pair[0].offset)) as f32;
            if encoded_srgb {
                // Canvas interpolates straight components, including transparent-stop RGB, in sRGB.
                let from = pair[0].color;
                let to = pair[1].color;
                let color = std::array::from_fn(|channel| {
                    from[channel] + (to[channel] - from[channel]) * t
                });
                return premultiply_srgb(color);
            }
            let from = premultiply_srgb(pair[0].color);
            let to = premultiply_srgb(pair[1].color);
            return std::array::from_fn(|channel| {
                from[channel] + (to[channel] - from[channel]) * t
            });
        }
    }
    premultiply_srgb(stops.last().unwrap().color)
}

/// One layer's gradient with stop colours premultiplied once and the axis divisions hoisted.
/// `at` performs the same operations on the same values as `gradient`, so it is bit-identical.
pub(super) struct GradientPlan<'a> {
    gradient: &'a Gradient,
    stops: &'a [rve_scene::GradientStop],
    premultiplied: Vec<[f32; 4]>,
    axis: [f64; 3],
}

impl<'a> GradientPlan<'a> {
    pub(super) fn new(gradient: &'a Gradient) -> Self {
        let (stops, axis) = match gradient {
            Gradient::Linear { start, end, stops } | Gradient::LinearSrgb { start, end, stops } => {
                let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
                let length = dx.hypot(dy);
                (stops, [dx / length, dy / length, length])
            }
            Gradient::Radial { stops, .. } => (stops, [0.0; 3]),
        };
        Self {
            gradient,
            stops,
            premultiplied: stops
                .iter()
                .map(|stop| premultiply_srgb(stop.color))
                .collect(),
            axis,
        }
    }

    pub(super) fn at(&self, x: f64, y: f64) -> [f32; 4] {
        let axis = self.axis;
        let (position, encoded_srgb) = match self.gradient {
            Gradient::Linear { start, .. } => (
                ((x - start[0]) * axis[0] + (y - start[1]) * axis[1]) / axis[2],
                false,
            ),
            Gradient::LinearSrgb { start, .. } => (
                ((x - start[0]) * axis[0] + (y - start[1]) * axis[1]) / axis[2],
                true,
            ),
            Gradient::Radial { center, radius, .. } => {
                (((x - center[0]).hypot(y - center[1])) / radius, false)
            }
        };
        self.color_at_position(position, encoded_srgb)
    }

    // Exact bit keys protect the stop-boundary and signed-zero behavior of the original sampler.
    pub(super) fn at_repeated_position(
        &self,
        x: f64,
        y: f64,
        cached: &mut Option<(u64, [f32; 4])>,
    ) -> [f32; 4] {
        let Gradient::LinearSrgb { start, .. } = self.gradient else {
            return self.at(x, y);
        };
        let position =
            ((x - start[0]) * self.axis[0] + (y - start[1]) * self.axis[1]) / self.axis[2];
        let key = position.to_bits();
        if let Some((previous, color)) = cached
            && *previous == key
        {
            return *color;
        }
        let color = self.color_at_position(position, true);
        *cached = Some((key, color));
        color
    }

    pub(super) fn repeats_horizontally(&self, affine: Affine) -> bool {
        // This conservative case keeps diagonals on the original direct path.
        matches!(self.gradient, Gradient::LinearSrgb { .. })
            && self.axis[0] == 0.0
            && affine.b == 0.0
    }

    fn color_at_position(&self, position: f64, encoded_srgb: bool) -> [f32; 4] {
        let stops = self.stops;
        if position <= stops[0].offset {
            return self.premultiplied[0];
        }
        for index in 1..stops.len() {
            if position <= stops[index].offset {
                let (from, to) = (&stops[index - 1], &stops[index]);
                let t = ((position - from.offset) / (to.offset - from.offset)) as f32;
                if encoded_srgb {
                    // Interpolated encoded colours differ per pixel, so this conversion stays per pixel.
                    let (from, to) = (from.color, to.color);
                    return premultiply_srgb(std::array::from_fn(|channel| {
                        from[channel] + (to[channel] - from[channel]) * t
                    }));
                }
                let (from, to) = (self.premultiplied[index - 1], self.premultiplied[index]);
                return std::array::from_fn(|channel| {
                    from[channel] + (to[channel] - from[channel]) * t
                });
            }
        }
        *self.premultiplied.last().unwrap()
    }
}

/// Device columns `[0]..[1]` and rows `[2]..[3]` outside which both `axis_coverage` factors of a
/// local rectangle `origin + (0..extent)` are zero. Conservative: two pixels of slack, and the
/// whole frame whenever the affine is too ill-conditioned or too large to bound rounding error.
pub(super) fn coverage_bounds(
    affine: Affine,
    origin: [f64; 2],
    extent: [f64; 2],
    footprint: [f64; 2],
    width: u32,
    height: u32,
) -> [u32; 4] {
    let full = [0, width, 0, height];
    let norm =
        affine.a * affine.a + affine.b * affine.b + affine.c * affine.c + affine.d * affine.d;
    let condition = norm / affine.determinant().abs();
    // Keep NaN on the conservative full-frame path, just like a failed comparison.
    if condition.is_nan() || condition > 1e6 {
        return full;
    }
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for local_x in [
        origin[0] - footprint[0],
        origin[0] + extent[0] + footprint[0],
    ] {
        for local_y in [
            origin[1] - footprint[1],
            origin[1] + extent[1] + footprint[1],
        ] {
            let magnitude = [
                (affine.a * local_x).abs() + (affine.c * local_y).abs() + affine.x.abs(),
                (affine.b * local_x).abs() + (affine.d * local_y).abs() + affine.y.abs(),
            ];
            if !(magnitude[0] <= 1e9 && magnitude[1] <= 1e9) {
                return full;
            }
            let (x, y) = affine.point(local_x, local_y);
            low = [low[0].min(x), low[1].min(y)];
            high = [high[0].max(x), high[1].max(y)];
        }
    }
    let edge = |value: f64, limit: u32| value.clamp(0.0, f64::from(limit)) as u32;
    [
        edge((low[0] - 2.0).floor(), width),
        edge((high[0] + 2.0).ceil(), width),
        edge((low[1] - 2.0).floor(), height),
        edge((high[1] + 2.0).ceil(), height),
    ]
}

/// `coverage_bounds` for the paths of `sample_raster` that multiply by rectangle coverage.
pub(super) fn raster_bounds(
    raster: &crate::pixel::PreparedRaster,
    affine: Affine,
    extent: [f64; 2],
    footprint: [f64; 2],
    width: u32,
    height: u32,
) -> [u32; 4] {
    if raster.strict.is_some() && raster.region.is_none() {
        return [0, width, 0, height];
    }
    match raster.region {
        None => coverage_bounds(affine, [0.0; 2], extent, footprint, width, height),
        Some(crate::pixel::PreparedImageRegion::Window { destination, .. }) => coverage_bounds(
            affine,
            [destination[0], destination[1]],
            [destination[2], destination[3]],
            footprint,
            width,
            height,
        ),
        // Every other region kind samples as transparent; leave the loop unclipped.
        #[allow(unreachable_patterns)]
        Some(_) => [0, width, 0, height],
    }
}

/// Smallest columns `[0]..[1]` and rows `[2]..[3]` holding every element for which `set` is true.
pub(super) fn set_bounds<T>(
    data: &[T],
    width: u32,
    height: u32,
    set: impl Fn(&T) -> bool,
) -> [u32; 4] {
    let mut bounds = [width, 0, height, 0];
    for (y, row) in data
        .chunks_exact(width as usize)
        .take(height as usize)
        .enumerate()
    {
        if let Some(first) = row.iter().position(&set) {
            let last = row.iter().rposition(&set).unwrap();
            bounds[0] = bounds[0].min(first as u32);
            bounds[1] = bounds[1].max(last as u32 + 1);
            bounds[2] = bounds[2].min(y as u32);
            bounds[3] = y as u32 + 1;
        }
    }
    if bounds[3] == 0 { [0; 4] } else { bounds }
}

pub(super) fn inverse(affine: Affine) -> Result<[f32; 6], RenderError> {
    let determinant = affine.determinant();
    if determinant.abs() < f64::MIN_POSITIVE {
        return Ok([0.0; 6]);
    }
    let values = [
        affine.d / determinant,
        -affine.b / determinant,
        -affine.c / determinant,
        affine.a / determinant,
        (affine.c * affine.y - affine.d * affine.x) / determinant,
        (affine.b * affine.x - affine.a * affine.y) / determinant,
    ];
    let result = values.map(|value| value as f32);
    if result.iter().any(|value| !value.is_finite()) {
        return Err(RenderError::InvalidGeometry);
    }
    Ok(result)
}

// Share finite kernel support with GPU damage tracking without allocating weights.
pub(super) fn gaussian_radius(sigma: f64) -> Result<usize, RenderError> {
    if !sigma.is_finite() || !(0.0..=64.0).contains(&sigma) {
        return Err(RenderError::ResourceLimit("Gaussian sigma"));
    }
    Ok((3.0 * sigma).ceil() as usize)
}

pub(super) fn gaussian_kernel(sigma: f64) -> Result<Vec<f32>, RenderError> {
    let radius = gaussian_radius(sigma)?;
    if sigma == 0.0 {
        return Ok(vec![1.0]);
    }
    let mut weights: Vec<f64> = (0..=radius)
        .map(|offset| (-0.5 * (offset as f64 / sigma).powi(2)).exp())
        .collect();
    let total = weights[0] + 2.0 * weights[1..].iter().sum::<f64>();
    for weight in &mut weights {
        *weight /= total;
    }
    Ok(weights.into_iter().map(|value| value as f32).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_scene::GradientStop;

    #[test]
    fn transparent_gradient_interpolates_linear_premultiplied_color() {
        let paint = Gradient::Linear {
            start: [0.0, 0.0],
            end: [2.0, 0.0],
            stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: [1.0, 0.0, 0.0, 0.0],
                },
                GradientStop {
                    offset: 1.0,
                    color: [0.0, 0.0, 1.0, 1.0],
                },
            ],
        };
        assert_eq!(gradient(Some(&paint), 1.0, 0.0), [0.0, 0.0, 0.5, 0.5]);
    }

    // Small deterministic generator; no dependency and no seed from the environment.
    fn next(state: &mut u64) -> f64 {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*state >> 11) as f64 / (1u64 << 53) as f64
    }

    #[test]
    fn gradient_plan_is_bit_identical_to_the_per_pixel_gradient() {
        let stops = |count: usize, state: &mut u64| -> Vec<GradientStop> {
            (0..count)
                .map(|index| GradientStop {
                    // Repeated offsets exercise the hard-boundary rule.
                    offset: if index % 3 == 2 {
                        0.5
                    } else {
                        index as f64 / (count - 1) as f64
                    },
                    color: std::array::from_fn(|_| next(state) as f32),
                })
                .collect()
        };
        let mut state = 7;
        for count in [2, 3, 5, 16] {
            let paints = [
                Gradient::Linear {
                    start: [3.0, -2.0],
                    end: [40.5, 17.25],
                    stops: stops(count, &mut state),
                },
                Gradient::LinearSrgb {
                    start: [0.0, 0.0],
                    end: [-13.0, 9.0],
                    stops: stops(count, &mut state),
                },
                Gradient::Radial {
                    center: [5.5, 6.5],
                    radius: 23.75,
                    stops: stops(count, &mut state),
                },
                // Degenerate axes produce NaN or infinite positions in both implementations.
                Gradient::Linear {
                    start: [1.0, 1.0],
                    end: [1.0, 1.0],
                    stops: stops(count, &mut state),
                },
                Gradient::Radial {
                    center: [0.0, 0.0],
                    radius: 0.0,
                    stops: stops(count, &mut state),
                },
            ];
            for paint in &paints {
                let plan = GradientPlan::new(paint);
                let mut points = vec![
                    [1.0, 1.0],
                    [0.0, 0.0],
                    [f64::NAN, 0.0],
                    [f64::INFINITY, 2.0],
                ];
                points.extend((0..4000).map(|_| {
                    [
                        next(&mut state) * 80.0 - 20.0,
                        next(&mut state) * 60.0 - 20.0,
                    ]
                }));
                for [x, y] in points {
                    assert_eq!(
                        plan.at(x, y).map(f32::to_bits),
                        gradient(Some(paint), x, y).map(f32::to_bits),
                        "{paint:?} at {x},{y}"
                    );
                }
            }
        }
    }

    #[test]
    fn repeated_gradient_positions_match_the_original_float_bits() {
        let stops = vec![
            GradientStop {
                offset: 0.0,
                color: [0.0, 0.4, 0.9, 0.0],
            },
            GradientStop {
                offset: 0.5,
                color: [0.1, 0.7, 0.2, 0.5],
            },
            GradientStop {
                offset: 0.5,
                color: [0.9, 0.2, 0.7, 0.8],
            },
            GradientStop {
                offset: 1.0,
                color: [1.0, 0.0, 0.2, 1.0],
            },
        ];
        let paint = Gradient::LinearSrgb {
            start: [0.0, 0.0],
            end: [0.0, 100.0],
            stops,
        };
        let plan = GradientPlan::new(&paint);
        let mut cache = None;
        // Repeated, nonmonotone positions include exact hard stops and transparent colours.
        for y in [
            0.0,
            -0.0,
            50.0,
            50.0,
            100.0,
            99.999,
            50.0,
            f64::NAN,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            for x in [-100.0, -0.0, 0.0, 300.0] {
                assert_eq!(
                    plan.at_repeated_position(x, y, &mut cache)
                        .map(f32::to_bits),
                    gradient(Some(&paint), x, y).map(f32::to_bits),
                    "gradient at {x},{y}"
                );
            }
        }
        // A diagonal gradient is not selected for caching by the raster loop.
        let diagonal = Gradient::LinearSrgb {
            start: [0.0, 0.0],
            end: [100.0, 100.0],
            stops: match paint {
                Gradient::LinearSrgb { stops, .. } => stops,
                _ => unreachable!(),
            },
        };
        let identity = Affine {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            x: 0.0,
            y: 0.0,
        };
        assert!(!GradientPlan::new(&diagonal).repeats_horizontally(identity));
    }

    #[test]
    fn clipped_sampling_loop_is_bit_identical_to_the_full_frame_loop() {
        let (width, height) = (61_u32, 47_u32);
        let image: Vec<[f32; 4]> = (0..35).map(|index| [index as f32 + 1.0; 4]).collect();
        let mut state = 11;
        let mut clipped_any = false;
        for case in 0..3000 {
            let scale = 10f64.powf(next(&mut state) * 6.0 - 3.0);
            let (sin, cos) = (next(&mut state) * 7.0).sin_cos();
            // Every tenth case is strongly sheared towards a singular matrix.
            let skew = if case % 10 == 0 {
                10f64.powf(-next(&mut state) * 9.0)
            } else {
                1.0
            };
            let affine = Affine {
                a: scale * cos,
                b: scale * sin,
                c: -scale * sin * skew + scale * cos * (1.0 - skew),
                d: scale * cos * skew + scale * sin * (1.0 - skew),
                x: next(&mut state) * 120.0 - 30.0,
                y: next(&mut state) * 100.0 - 30.0,
            };
            if affine.determinant().abs() < f64::MIN_POSITIVE {
                continue;
            }
            let Ok(inverse) = inverse(affine) else {
                continue;
            };
            let footprint = if case % 7 == 0 {
                [0.0; 2]
            } else {
                [
                    0.5 * f64::from(inverse[0].abs() + inverse[2].abs()),
                    0.5 * f64::from(inverse[1].abs() + inverse[3].abs()),
                ]
            };
            let extent = [
                next(&mut state) * 30.0 / scale,
                (next(&mut state) * 30.0 - 2.0) / scale,
            ];
            let origin = if case % 3 == 0 {
                [next(&mut state) * 5.0, -next(&mut state) * 5.0]
            } else {
                [0.0; 2]
            };
            let sample = |x: u32, y: u32| {
                let (local_x, local_y) =
                    affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                sample_pixels(
                    &image,
                    7,
                    5,
                    local_x - origin[0],
                    local_y - origin[1],
                    extent[0],
                    extent[1],
                    footprint,
                )
            };
            let mut full = vec![[0.0_f32; 4]; (width * height) as usize];
            for y in 0..height {
                for x in 0..width {
                    full[(y * width + x) as usize] = sample(x, y);
                }
            }
            let bounds = coverage_bounds(affine, origin, extent, footprint, width, height);
            clipped_any |= bounds != [0, width, 0, height];
            let mut clipped = vec![[0.0_f32; 4]; (width * height) as usize];
            for y in bounds[2]..bounds[3] {
                for x in bounds[0]..bounds[1] {
                    clipped[(y * width + x) as usize] = sample(x, y);
                }
            }
            for (index, (new, old)) in clipped.iter().zip(&full).enumerate() {
                assert_eq!(
                    new.map(f32::to_bits),
                    old.map(f32::to_bits),
                    "case {case} pixel {index}"
                );
            }
        }
        assert!(clipped_any);
        let wild = Affine {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            x: 1e12,
            y: 0.0,
        };
        assert_eq!(
            coverage_bounds(wild, [0.0; 2], [4.0; 2], [0.5; 2], 8, 8),
            [0, 8, 0, 8]
        );
        assert_eq!(
            coverage_bounds(
                Affine { x: 0.0, ..wild },
                [0.0; 2],
                [f64::NAN, 4.0],
                [0.5; 2],
                8,
                8
            ),
            [0, 8, 0, 8]
        );
    }

    #[test]
    fn set_bounds_encloses_exactly_the_set_elements() {
        assert_eq!(set_bounds(&[0_u8; 12], 4, 3, |value| *value != 0), [0; 4]);
        let mut data = [0_u8; 20];
        data[5 + 3] = 1;
        data[10 + 1] = 9;
        assert_eq!(set_bounds(&data, 5, 4, |value| *value != 0), [1, 4, 1, 3]);
        assert_eq!(
            set_bounds(&[-0.0_f32, 0.0], 2, 1, |value| value.to_bits() != 0),
            [0, 1, 0, 1]
        );
    }

    #[test]
    fn gaussian_weights_are_normalized_symmetric_and_sigma_zero_identity() {
        assert_eq!(gaussian_kernel(0.0).unwrap(), [1.0]);
        for sigma in [0.01, 0.5, 2.0, 64.0] {
            let weights = gaussian_kernel(sigma).unwrap();
            let sum = weights[0] + 2.0 * weights[1..].iter().sum::<f32>();
            assert!((sum - 1.0).abs() < 1e-6);
            assert!(weights.windows(2).all(|pair| pair[0] >= pair[1]));
        }
    }
}
