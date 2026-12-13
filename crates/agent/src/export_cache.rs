// Acquire one lossless frame at a time; all AV1 frames are encoded afresh by the media crate.
use crate::{AgentError, ErrorCode};
use rve_media::{FrameSource, FrameSourceStats, MediaError};
use rve_project::{FrameCache, Project};
use rve_render::{Backend, Frame, Renderer};
use rve_scene::Scene;
use std::collections::BTreeSet;

pub const EXPORT_CACHE_BYTES: u64 = 128 * 1024 * 1024;
// Include each cache record's fixed header in the same bound as FrameCache.
const MAX_PENDING_BYTES: u64 = 64 * 1024 * 1024;
const FRAME_HEADER_BYTES: u64 = 48;
const MAX_BATCH_FRAMES: usize = 32;

pub fn engine_build_identity() -> &'static str {
    // A dependency feature can change rasterization without reaching this crate's build-script env.
    static IDENTITY: std::sync::OnceLock<(u32, String)> = std::sync::OnceLock::new();
    let (owner, identity) = IDENTITY.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-compiled-pipeline-and-renderer-v2\0");
        hash.update(env!("RVE_ENGINE_BUILD_ID").as_bytes());
        hash.update(rve_render::renderer_fingerprint().as_bytes());
        (std::process::id(), hash.finalize().to_hex().to_string())
    });
    // Do not reuse an inherited checkpoint identity when renderer provenance is process-scoped.
    assert!(
        !rve_render::renderer_fingerprint_is_process_scoped() || *owner == std::process::id(),
        "process-scoped engine identity inherited after fork; exec before starting jobs"
    );
    identity.as_str()
}

pub struct CachedFrameSource<'a> {
    project: &'a Project,
    renderer: Renderer,
    cache: Option<FrameCache>,
    backend: &'static str,
    cache_identity: String,
    stats: FrameSourceStats,
    batch_size: usize,
    cache_budget: u64,
    pending_bytes: u64,
    pending: Vec<(String, Frame)>,
    protected: BTreeSet<String>,
}

impl<'a> CachedFrameSource<'a> {
    pub fn new(project: &'a Project, backend: Backend, budget: u64) -> Result<Self, AgentError> {
        Self::with_cache(project, backend, Some(budget), 1)
    }

    /// Batch lossless frame-cache writes; pending frames may be lost on interruption.
    pub fn with_batch(
        project: &'a Project,
        backend: Backend,
        budget: u64,
        batch_size: usize,
    ) -> Result<Self, AgentError> {
        Self::with_cache(project, backend, Some(budget), batch_size)
    }

    /// Stream every requested frame without opening or writing the frame cache.
    pub fn uncached(project: &'a Project, backend: Backend) -> Result<Self, AgentError> {
        Self::with_cache(project, backend, None, 1)
    }

    /// Preserve cache entries present at restart until their first lookup.
    ///
    /// If protected entries consume the quota, new frames may remain uncached. Unrelated
    /// or never-requested keys can therefore prevent cache progress for the entire source
    /// lifetime, including after another crash. This explicit policy does not change jobs.
    pub fn with_recovery_preservation(
        project: &'a Project,
        backend: Backend,
        budget: u64,
    ) -> Result<Self, AgentError> {
        Self::with_recovery_preservation_batch(project, backend, budget, 1)
    }

    /// Combine recovery preservation with bounded, potentially lossy pending batches.
    pub fn with_recovery_preservation_batch(
        project: &'a Project,
        backend: Backend,
        budget: u64,
        batch_size: usize,
    ) -> Result<Self, AgentError> {
        let mut source = Self::with_cache(project, backend, Some(budget), batch_size)?;
        // Cache identities are lowercase hex; fold recovered hints once for consistent removal.
        source.protected = source
            .cache
            .as_ref()
            .expect("enabled")
            .recovery_keys()?
            .into_iter()
            .map(|mut key| {
                key.make_ascii_lowercase();
                key
            })
            .collect();
        Ok(source)
    }

    fn with_cache(
        project: &'a Project,
        backend: Backend,
        budget: Option<u64>,
        batch_size: usize,
    ) -> Result<Self, AgentError> {
        if !(1..=MAX_BATCH_FRAMES).contains(&batch_size) {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "cache batch size must be between 1 and 32",
            ));
        }
        let renderer =
            Renderer::new_with_inputs(&project.scene, project.render_inputs.clone(), backend)
                .map_err(|error| AgentError::new(ErrorCode::Render, error))?;
        let backend = match backend {
            Backend::Cpu => "cpu-linear-v1",
            Backend::Cinema => rve_render::scene3d::cinema::cache_tag(),
            Backend::Gpu => "vello-linear-v1",
        };
        // Keep the same effective-state key contract as preview, so unchanged dependencies can reuse frames.
        let cache_identity = format!(
            "{backend}:{}:{}:{}:{}",
            rve_render::renderer_fingerprint(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            renderer.gpu_adapter_info().unwrap_or("none")
        );
        // Resume source identity also binds host-installed code, independent of frame-key callers.
        let mut source_identity = blake3::Hasher::new();
        source_identity.update(cache_identity.as_bytes());
        source_identity.update(project.render_inputs.kernels.fingerprint().as_bytes());
        let identity = *source_identity.finalize().as_bytes();
        let cache = budget
            .map(|budget| FrameCache::new(&project.root, budget))
            .transpose()?;
        Ok(Self {
            project,
            renderer,
            cache,
            backend,
            cache_identity,
            stats: FrameSourceStats {
                identity: Some(identity),
                ..FrameSourceStats::default()
            },
            batch_size,
            cache_budget: budget.unwrap_or(0),
            pending_bytes: 0,
            pending: Vec::new(),
            protected: BTreeSet::new(),
        })
    }

    /// Publish all pending cache entries before successful bundle publication.
    pub fn flush_cache(&mut self) -> Result<(), MediaError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let cache = self
            .cache
            .as_ref()
            .ok_or_else(|| MediaError::Render("pending cache has no writer".into()))?;
        let entries: Vec<_> = self
            .pending
            .iter()
            .map(|(key, frame)| (key.as_str(), frame))
            .collect();
        if self.protected.is_empty() {
            cache
                .store_batch(&entries)
                .map_err(|error| MediaError::Render(error.to_string()))?;
        } else {
            // If the complete batch cannot fit, try only the newest frame once.
            // This preserves protected entries and bounds additional quota scans to one.
            let stored = cache
                .store_batch_protecting(&entries, &self.protected)
                .map_err(|error| MediaError::Render(error.to_string()))?;
            if !stored {
                let (key, frame) = entries.last().expect("pending is nonempty");
                cache
                    .store_protecting(key, frame, &self.protected)
                    .map_err(|error| MediaError::Render(error.to_string()))?;
            }
        }
        self.pending.clear();
        self.pending_bytes = 0;
        Ok(())
    }

    fn cache_frame(&mut self, key: &str, frame: &Frame) -> Result<(), MediaError> {
        let total = u64::try_from(frame.rgba.len())
            .map_err(|_| MediaError::Overflow)?
            .checked_add(FRAME_HEADER_BYTES)
            .ok_or(MediaError::Overflow)?;
        // Preserve the existing oversized-frame skip and avoid retaining oversized copies.
        if self.batch_size == 1 || total > self.cache_budget || total > MAX_PENDING_BYTES {
            self.flush_cache()?;
            return self
                .cache
                .as_ref()
                .expect("cache is enabled")
                .store_protecting(key, frame, &self.protected)
                .map(|_| ())
                .map_err(|error| MediaError::Render(error.to_string()));
        }
        let limit = self.cache_budget.min(MAX_PENDING_BYTES);
        if self
            .pending_bytes
            .checked_add(total)
            .ok_or(MediaError::Overflow)?
            > limit
        {
            self.flush_cache()?;
        }
        self.pending.push((key.to_owned(), frame.clone()));
        self.pending_bytes = self
            .pending_bytes
            .checked_add(total)
            .ok_or(MediaError::Overflow)?;
        if self.pending.len() >= self.batch_size {
            self.flush_cache()?;
        }
        Ok(())
    }

    pub fn backend(&self) -> &'static str {
        self.backend
    }
    pub fn gpu_adapter_info(&self) -> Option<&str> {
        self.renderer.gpu_adapter_info()
    }
    pub fn identity(&self) -> [u8; 32] {
        self.stats.identity.expect("initialized source identity")
    }

    pub fn cache_key(&self, index: u64) -> Result<String, AgentError> {
        Ok(self
            .cache
            .as_ref()
            .ok_or_else(|| AgentError::new(ErrorCode::InvalidRequest, "frame cache is disabled"))?
            .key_with_backend(self.project, index, &self.cache_identity)?)
    }
}

impl FrameSource for CachedFrameSource<'_> {
    fn frame(&mut self, scene: &Scene, index: u64) -> Result<Frame, MediaError> {
        if !std::ptr::eq(scene, &self.project.scene) {
            return Err(MediaError::Render(
                "cached source requires its immutable captured project scene".into(),
            ));
        }
        let prepared = self
            .renderer
            .prepare_frame(scene, index)
            .map_err(|error| MediaError::Render(error.to_string()))?;
        self.stats.record_preparation(
            u64::try_from(prepared.metadata_bytes()).map_err(|_| MediaError::Overflow)?,
        );
        let key = self
            .cache
            .as_ref()
            .map(|cache| cache.key_with_prepared(self.project, &prepared, &self.cache_identity))
            .transpose()
            .map_err(|error| MediaError::Render(error.to_string()))?;
        if let Some(key) = &key {
            // Once requested, an initial hint no longer protects this entry from later eviction.
            self.protected.remove(key);
        }
        // Repeated effective keys can reuse pending frames without duplicate batch entries.
        let pending = key.as_ref().and_then(|key| {
            self.pending
                .iter()
                .find(|(entry, _)| entry == key)
                .map(|(_, frame)| frame.clone())
        });
        let cached = match (&self.cache, &key, pending) {
            (_, _, Some(frame)) => Some(frame),
            (Some(cache), Some(key), None) => cache
                .load(key, scene.width, scene.height)
                .map_err(|error| MediaError::Render(error.to_string()))?,
            _ => None,
        };
        let frame = match cached {
            Some(frame) => {
                self.stats.cache_hits = self
                    .stats
                    .cache_hits
                    .checked_add(1)
                    .ok_or(MediaError::Overflow)?;
                frame
            }
            None => {
                // Missing, evicted or checksum-rejected frames are recomputed by the selected real renderer.
                let frame = self
                    .renderer
                    .render_prepared(scene, &prepared)
                    .map_err(|error| MediaError::Render(error.to_string()))?;
                if let Some(diagnostics) = self.renderer.last_render_diagnostics() {
                    self.stats.record_render(diagnostics)?;
                }
                if let Some(key) = &key {
                    self.cache_frame(key, &frame)?;
                    self.stats.cache_misses = self
                        .stats
                        .cache_misses
                        .checked_add(1)
                        .ok_or(MediaError::Overflow)?;
                }
                frame
            }
        };
        self.stats.frames_requested = self
            .stats
            .frames_requested
            .checked_add(1)
            .ok_or(MediaError::Overflow)?;
        Ok(frame)
    }

    fn source_stats(&self) -> FrameSourceStats {
        self.stats
    }
}
