//! Captured raster timelines and bounded native vector playback for clip layers.
use std::{
    num::NonZeroU32,
    sync::{Arc, Mutex},
};

use rve_render::{
    Backend, ClipFrameMemoryBudget, ClipFrameMemoryLease, ClipFrameProvider, ClipFrameSnapshot,
    Renderer, RendererInputs,
};
use rve_scene::{FrameRate, Scene};

/// Exclusive source-frame boundaries retain variable raster frame durations exactly.
#[cfg(any(feature = "gif-decode", test))]
pub(crate) struct RasterTimeline {
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
    pub frames: Vec<(u64, Arc<[u8]>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnimatedFormat {
    Gif,
    Lottie,
    PngSequence,
}

pub(crate) struct AnimatedSource {
    pub provider: Arc<dyn ClipFrameProvider>,
    pub fps: FrameRate,
    pub frames: u64,
    pub width: u32,
    pub height: u32,
}

/// Only explicit clip extensions select a decoder. Ordinary JSON assets keep their existing meaning.
pub(crate) fn format(path: &str) -> Option<AnimatedFormat> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".gif") {
        Some(AnimatedFormat::Gif)
    } else if lower.ends_with(".lottie.json") {
        Some(AnimatedFormat::Lottie)
    } else if lower.ends_with(".rvepng") {
        Some(AnimatedFormat::PngSequence)
    } else {
        None
    }
}

pub(crate) fn source_frame(
    pts: i64,
    timescale: NonZeroU32,
    fps: FrameRate,
) -> Result<Option<u64>, String> {
    fps.validate().map_err(|error| error.to_string())?;
    if pts < 0 {
        return Ok(None);
    }
    // Wide rational arithmetic avoids accumulating rounded frame timestamps.
    let index = u128::try_from(pts)
        .map_err(|_| "negative clip timestamp")?
        .checked_mul(u128::from(fps.numerator))
        .ok_or("clip timestamp overflow")?
        / (u128::from(timescale.get()) * u128::from(fps.denominator));
    Ok(u64::try_from(index).ok())
}

pub(crate) fn identity(format: AnimatedFormat, bytes: &[u8]) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-animated-clip-provider-v1");
    hash.update(include_bytes!("animated_clip.rs"));
    // Source identity also changes when the locked decoding dependencies change.
    hash.update(include_bytes!("../../../Cargo.lock"));
    match format {
        AnimatedFormat::Gif => {
            hash.update(b"gif-frames-v1");
            #[cfg(feature = "gif-decode")]
            hash.update(include_bytes!("animated_gif.rs"));
        }
        AnimatedFormat::Lottie => {
            hash.update(b"lottie-native-cpu-v1");
            hash.update(include_bytes!("lottie_clip.rs"));
            hash.update(include_bytes!("lottie_path.rs"));
            // The renderer fingerprint includes its dependency scope when process-local.
            hash.update(rve_render::renderer_fingerprint().as_bytes());
        }
        AnimatedFormat::PngSequence => {
            hash.update(b"rvepng-native-v1");
            hash.update(include_bytes!("png_sequence.rs"));
        }
    }
    hash.update(bytes);
    hash.finalize()
}

#[cfg(any(feature = "gif-decode", test))]
struct RasterProvider {
    identity: blake3::Hash,
    timeline: RasterTimeline,
    resident: u64,
    max_bytes: u64,
}

#[cfg(any(feature = "gif-decode", test))]
impl ClipFrameProvider for RasterProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }

    fn resident_bytes(&self) -> u64 {
        self.resident
    }

    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String> {
        let Some(frame) = source_frame(pts, timescale, self.timeline.fps)? else {
            return Ok(None);
        };
        let index = self
            .timeline
            .frames
            .partition_point(|(end, _)| *end <= frame);
        let Some((_, pixels)) = self.timeline.frames.get(index) else {
            return Ok(None);
        };
        // Capture the requested clock, while the pixels come from its containing frame.
        ClipFrameSnapshot::new(
            self.timeline.width,
            self.timeline.height,
            pts,
            timescale,
            Arc::clone(pixels),
            self.max_bytes,
        )
        .map(Some)
        .map_err(str::to_owned)
    }
}

#[cfg(any(feature = "gif-decode", test))]
fn raster_source(
    format: AnimatedFormat,
    bytes: &[u8],
    timeline: RasterTimeline,
    max_bytes: u64,
) -> Result<AnimatedSource, String> {
    timeline.fps.validate().map_err(|error| error.to_string())?;
    let frame_bytes =
        ClipFrameSnapshot::validate_storage(timeline.width, timeline.height, max_bytes)
            .map_err(str::to_owned)?;
    let mut previous = 0_u64;
    let mut resident = (std::mem::size_of::<RasterProvider>() as u64)
        .checked_add(
            (timeline.frames.capacity() as u64)
                .saturating_mul(std::mem::size_of::<(u64, Arc<[u8]>)>() as u64),
        )
        .ok_or("animated frame metadata overflow")?;
    for (end, pixels) in &timeline.frames {
        if *end <= previous || pixels.len() as u64 != frame_bytes {
            return Err("invalid animated frame boundaries or pixel storage".into());
        }
        previous = *end;
        // Include Arc headers as well as payload; repeated allocations are safely overcounted.
        resident = resident
            .checked_add(frame_bytes)
            .and_then(|size| size.checked_add(2 * std::mem::size_of::<usize>() as u64))
            .ok_or("animated frame storage overflow")?;
    }
    if previous == 0 || resident > max_bytes {
        return Err("animated frames exceed the captured memory budget".into());
    }
    let result = AnimatedSource {
        fps: timeline.fps,
        frames: previous,
        width: timeline.width,
        height: timeline.height,
        provider: Arc::new(RasterProvider {
            identity: identity(format, bytes),
            timeline,
            resident,
            max_bytes,
        }),
    };
    Ok(result)
}

// The compiler accepts a limited, self-contained vector subset. Rendering is serialized globally so
// providers cannot multiply native CPU working sets through concurrent frame requests.
static LOTTIE_RENDER_LOCK: Mutex<()> = Mutex::new(());
const MAX_LOTTIE_PIXEL_VISITS: u64 = 512_000_000;

struct LottieProvider {
    identity: blake3::Hash,
    scene: Arc<Scene>,
    // Model memory remains charged while the captured provider or its clones are live.
    _scene_lease: ClipFrameMemoryLease,
    scene_bytes: u64,
    work_bytes: u64,
    frames: u64,
    width: u32,
    height: u32,
    fps: FrameRate,
    frame_budget: ClipFrameMemoryBudget,
    work_budget: ClipFrameMemoryBudget,
}

fn lottie_work_bound(scene: &Scene) -> Result<u64, String> {
    if !scene.assets.is_empty() || !scene.fonts.is_empty() || scene.audio.is_some() {
        return Err("Lottie clip must not depend on external assets, fonts or audio".into());
    }
    if scene.background != [0.0; 4] || scene.duration_frames == 0 {
        return Err("Lottie clip must have a transparent canvas and positive duration".into());
    }
    let root_pixels = u64::from(scene.width)
        .checked_mul(u64::from(scene.height))
        .ok_or("Lottie canvas size overflow")?;
    let mut largest_child = 0_u64;
    let mut visits = root_pixels
        .checked_mul((scene.layers.len() as u64).max(1))
        .ok_or("Lottie work overflow")?;
    for child in &scene.compositions {
        if child
            .layers
            .iter()
            .any(|layer| matches!(layer.content, rve_scene::Content::Composition { .. }))
        {
            return Err("nested Lottie compositions exceed the admitted surface model".into());
        }
        let pixels = u64::from(child.width)
            .checked_mul(u64::from(child.height))
            .ok_or("Lottie composition size overflow")?;
        largest_child = largest_child.max(pixels);
        visits = visits
            .checked_add(
                pixels
                    .checked_mul((child.layers.len() as u64).max(1))
                    .ok_or("Lottie work overflow")?,
            )
            .ok_or("Lottie work overflow")?;
    }
    if visits > MAX_LOTTIE_PIXEL_VISITS {
        return Err("Lottie sampled frame exceeds the pixel-work budget".into());
    }
    // Reserve one root and one child surface and the renderer's prepared/vector ceilings.
    let surface = root_pixels
        .checked_add(largest_child)
        .and_then(|pixels| pixels.checked_mul(73))
        .ok_or("Lottie working surface overflow")?;
    let work = surface
        .checked_add(160 * 1024 * 1024)
        .ok_or("Lottie working set overflow")?;
    Ok(work)
}

impl ClipFrameProvider for LottieProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }

    fn resident_bytes(&self) -> u64 {
        self.scene_bytes
    }

    fn frame_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        Some(self.frame_budget.clone())
    }

    fn decoder_reference_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        Some(self.work_budget.clone())
    }

    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String> {
        let Some(frame) = source_frame(pts, timescale, self.fps)? else {
            return Ok(None);
        };
        if frame >= self.frames {
            return Ok(None);
        }
        let _lock = LOTTIE_RENDER_LOCK
            .lock()
            .map_err(|_| "Lottie render lock is poisoned".to_string())?;
        let _work = self
            .work_budget
            .try_reserve(self.work_bytes)
            .map_err(str::to_owned)?;
        let bytes = ClipFrameSnapshot::validate_storage(
            self.width,
            self.height,
            self.frame_budget.limit_bytes(),
        )
        .map_err(str::to_owned)?;
        // Account for output capacity and one overlapping frame-sized allocation.
        let reserve = bytes.checked_mul(2).ok_or("Lottie output size overflow")?;
        let lease = self
            .frame_budget
            .try_reserve(reserve)
            .map_err(str::to_owned)?;
        let mut renderer =
            Renderer::new_with_inputs(&self.scene, RendererInputs::default(), Backend::Cpu)
                .map_err(|error| format!("Lottie renderer setup failed: {error}"))?;
        let output = renderer
            .render(&self.scene, frame)
            .map_err(|error| format!("Lottie frame rendering failed: {error}"))?;
        drop(renderer);
        ClipFrameSnapshot::from_reserved_rgba(
            output.width,
            output.height,
            pts,
            timescale,
            output.rgba,
            lease,
            self.frame_budget.limit_bytes(),
        )
        .map(Some)
        .map_err(str::to_owned)
    }
}

/// Capture a compiled scene in the same pools as other clip providers.
pub(crate) fn open_lottie(
    bytes: &[u8],
    frame_budget: ClipFrameMemoryBudget,
    work_budget: ClipFrameMemoryBudget,
) -> Result<AnimatedSource, String> {
    // Compilation uses the shared working pool too, before parsing any external bytes.
    let _lock = LOTTIE_RENDER_LOCK
        .lock()
        .map_err(|_| "Lottie render lock is poisoned".to_string())?;
    let parse_bytes = (bytes.len() as u64)
        .checked_mul(32)
        .and_then(|n| n.checked_add(4 * 1024 * 1024))
        .ok_or("Lottie parser working size overflow")?;
    let _parse_lease = work_budget
        .try_reserve(parse_bytes)
        .map_err(str::to_owned)?;
    let scene = super::lottie_clip::compile(bytes)?;
    scene
        .validate()
        .map_err(|errors| format!("invalid Lottie scene: {errors:?}"))?;
    let work = lottie_work_bound(&scene)?;
    if work > work_budget.limit_bytes() {
        return Err("Lottie sampled frame exceeds the shared working-set budget".into());
    }
    let output_bytes =
        ClipFrameSnapshot::validate_storage(scene.width, scene.height, frame_budget.limit_bytes())
            .map_err(str::to_owned)?;
    let mut serialized = SceneByteCount(0);
    serde_json::to_writer(&mut serialized, &scene)
        .map_err(|error| format!("cannot measure Lottie scene: {error}"))?;
    // The multiplier conservatively models decoded strings, vectors and control allocations.
    // It is a logical reservation, not a bound on allocator or process overhead.
    let scene_bytes = serialized
        .0
        .checked_mul(32)
        .ok_or("Lottie scene storage overflow")?
        .checked_add(std::mem::size_of::<LottieProvider>() as u64)
        .and_then(|size| size.checked_add(2 * std::mem::size_of::<usize>() as u64))
        .ok_or("Lottie scene storage overflow")?;
    let required = output_bytes
        .checked_mul(2)
        .and_then(|v| v.checked_add(scene_bytes))
        .and_then(|v| v.checked_add(frame_budget.used_bytes()))
        .ok_or("Lottie frame budget overflow")?;
    if required > frame_budget.limit_bytes() {
        return Err("Lottie scene and output exceed the shared frame budget".into());
    }
    let scene_lease = frame_budget
        .try_reserve(scene_bytes)
        .map_err(str::to_owned)?;
    let provider = LottieProvider {
        identity: identity(AnimatedFormat::Lottie, bytes),
        frames: scene.duration_frames,
        width: scene.width,
        height: scene.height,
        fps: scene.fps,
        scene: Arc::new(scene),
        _scene_lease: scene_lease,
        scene_bytes,
        work_bytes: work,
        frame_budget,
        work_budget,
    };
    Ok(AnimatedSource {
        fps: provider.fps,
        frames: provider.frames,
        width: provider.width,
        height: provider.height,
        provider: Arc::new(provider),
    })
}

struct SceneByteCount(u64);

impl std::io::Write for SceneByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| std::io::Error::other("Lottie scene size overflow"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn open_gif(bytes: &[u8], max_bytes: u64) -> Result<AnimatedSource, String> {
    #[cfg(feature = "gif-decode")]
    {
        let timeline = super::animated_gif::decode(bytes, max_bytes)?;
        raster_source(AnimatedFormat::Gif, bytes, timeline, max_bytes)
    }
    #[cfg(not(feature = "gif-decode"))]
    {
        let _ = (bytes, max_bytes);
        Err("GIF clips require a build with the gif-decode feature".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raster_provider_uses_exclusive_rational_boundaries_and_requested_pts() {
        let timeline = RasterTimeline {
            width: 1,
            height: 1,
            fps: FrameRate {
                numerator: 30_000,
                denominator: 1001,
            },
            frames: vec![
                (2, Arc::from([255, 0, 0, 255])),
                (5, Arc::from([0, 255, 0, 128])),
            ],
        };
        let source =
            raster_source(AnimatedFormat::PngSequence, b"fixture", timeline, 4096).unwrap();
        let ts = NonZeroU32::new(30_000).unwrap();
        assert_eq!(source.frames, 5);
        assert!(source.provider.frame_at(-1, ts).unwrap().is_none());
        for (pts, expected) in [
            (0, [255, 0, 0, 255]),
            (2001, [255, 0, 0, 255]),
            (2002, [0, 255, 0, 128]),
            (5004, [0, 255, 0, 128]),
        ] {
            let frame = source.provider.frame_at(pts, ts).unwrap().unwrap();
            assert_eq!(frame.rgba(), &expected);
            assert_eq!(frame.pts(), pts);
            assert_eq!(frame.timescale(), ts);
        }
        assert!(source.provider.frame_at(5005, ts).unwrap().is_none());
        // The same instant expressed in another timebase selects the same source pixels.
        let frame = source
            .provider
            .frame_at(1001, NonZeroU32::new(15_000).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(frame.rgba(), &[0, 255, 0, 128]);
    }

    #[test]
    fn animated_extensions_are_explicit() {
        assert_eq!(format("dir/animation.GIF"), Some(AnimatedFormat::Gif));
        assert_eq!(
            format("dir/animation.LOTTIE.JSON"),
            Some(AnimatedFormat::Lottie)
        );
        assert_eq!(format("frames.rvepng"), Some(AnimatedFormat::PngSequence));
        assert_eq!(format("ordinary.json"), None);
    }

    #[test]
    fn png_archive_keeps_its_fractional_rate_and_exclusive_end() {
        let png = include_bytes!(
            "../../../examples/handoff-visual/goldens/anchor/quarter-turns/frame-000000.png"
        );
        let fps = FrameRate {
            numerator: 30_000,
            denominator: 1001,
        };
        let encoded =
            super::super::png_sequence::pack_png_sequence(fps, &[png, png], 16 * 1024 * 1024)
                .unwrap();
        let source = super::super::png_sequence::open_source(
            Arc::from(encoded),
            ClipFrameMemoryBudget::new(16 * 1024 * 1024),
            ClipFrameMemoryBudget::new(64 * 1024 * 1024),
            &mut || false,
        )
        .unwrap();
        assert_eq!(source.fps, fps);
        assert_eq!((source.width, source.height, source.frames), (272, 176, 2));
        let ts = NonZeroU32::new(30_000).unwrap();
        assert!(source.provider.frame_at(2001, ts).unwrap().is_some());
        assert!(source.provider.frame_at(2002, ts).unwrap().is_none());
    }

    #[test]
    fn lottie_snapshot_matches_native_renderer_and_owns_its_budget() {
        let value = serde_json::json!({
            "v":"5.9.0", "fr":30, "ip":0, "op":3, "w":32, "h":32,
            "assets":[], "layers":[{
                "ty":1, "ind":1, "ip":0, "op":3, "st":0,
                "sw":16, "sh":16, "sc":"#ff0000",
                "ks":{
                    "a":{"a":0,"k":[0,0]}, "p":{"a":0,"k":[0,0]},
                    "s":{"a":0,"k":[100,100]}, "r":{"a":0,"k":0},
                    "o":{"a":0,"k":50}
                }
            }]
        });
        let bytes = serde_json::to_vec(&value).unwrap();
        let frame_pool = ClipFrameMemoryBudget::new(4 * 1024 * 1024);
        let work_pool = ClipFrameMemoryBudget::new(256 * 1024 * 1024);
        let source = open_lottie(&bytes, frame_pool.clone(), work_pool.clone()).unwrap();
        assert!(frame_pool.used_bytes() > 0);
        assert_eq!(work_pool.used_bytes(), 0);
        assert!(
            source
                .provider
                .frame_memory_budget()
                .unwrap()
                .same_pool(&frame_pool)
        );
        assert!(
            source
                .provider
                .decoder_reference_memory_budget()
                .unwrap()
                .same_pool(&work_pool)
        );
        assert!(
            open_lottie(
                &bytes,
                ClipFrameMemoryBudget::new(4 * 1024 * 1024),
                ClipFrameMemoryBudget::new(8 * 1024 * 1024),
            )
            .is_err()
        );
        let scene = super::super::lottie_clip::compile(&bytes).unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        let expected = renderer.render(&scene, 1).unwrap();
        let ts = NonZeroU32::new(30).unwrap();
        let actual = source.provider.frame_at(1, ts).unwrap().unwrap();
        assert_eq!(actual.rgba(), expected.rgba);
        assert!(
            source
                .provider
                .frame_memory_budget()
                .unwrap()
                .same_pool(&actual.frame_memory_budget().unwrap())
        );
        assert!(source.provider.frame_at(3, ts).unwrap().is_none());
        drop(actual);
        drop(source);
        assert_eq!(frame_pool.used_bytes(), 0);
        assert_eq!(work_pool.used_bytes(), 0);
    }
}
