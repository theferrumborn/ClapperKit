//! Ordered resource versions for vector/assets, linear paint, separable filters and masks.

use crate::{Backend, RenderError, validate};
use rve_scene::{Content, Effect, EvaluatedVisual, FrameSample, Scene};
use std::collections::{BTreeMap, BTreeSet};

// Non-root resources carry a target handle; two live accumulators never alias by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TargetResource {
    Accumulator,
    Coverage,
    DecodedAsset,
    AssetPixels,
    PreparedPalette,
    PreparedBrush,
    PreparedGlyphField,
    PreparedNative3d,
    Layer,
    ScratchA,
    ScratchB,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Resource {
    Target(u32, TargetResource),
    EvaluatedScene,
    AudioEnvelopeValue,
    LinearAccumulator,
    CoverageTexture,
    DecodedAsset,
    AssetPixels,
    PreparedPalette,
    PreparedBrush,
    PreparedGlyphField,
    PreparedNative3d,
    // These GPU upload slots are physically shared across targets. Keep their
    // latest writer global when a child or effect overwrites the resident data.
    IndexBytes,
    PaletteTable,
    BrushMetadata,
    GlyphFieldMetadata,
    // A native viewport is consumed before the next source or mask replaces it.
    Native3dViewport,
    LayerPixels,
    ScratchA,
    ScratchB,
    OutputTexture,
    ReadbackBuffer,
    FrameBytes,
    TemporalAccumulator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassKind {
    SceneEvaluation,
    AudioEnvelopeSample,
    AudioDriverPlacement,
    Clear,
    Vector,
    BrushPrepare,
    BrushUpload,
    BrushPaint,
    GlyphFieldPrepare,
    GlyphFieldUpload,
    GlyphFieldPaint,
    Native3dPrepare,
    Native3dRender,
    Text,
    AssetDecode,
    AssetUpload,
    IndexedAssetDecode,
    IndexedAssetUpload,
    PalettePrepare,
    PaletteUpload,
    Paint,
    BlurHorizontal,
    BlurVertical,
    BlurCommit,
    GlowComposite,
    EffectSnapshot,
    ShadowComposite,
    BloomExtract,
    BloomComposite,
    Grain,
    Displacement,
    Kernel,
    PixelGrid,
    PaletteQuantize,
    AlphaOutline,
    OwnerPixelGridPalette,
    BackdropSnapshot,
    BackdropComposite,
    MaskPaint,
    MaskApply,
    Composite,
    ColorEncode,
    PixelCanvasResolve,
    Readback,
    Frame,
    TemporalClear,
    TemporalAdd,
    TemporalResolve,
}

#[derive(Clone, Debug)]
pub struct Pass {
    pub sample_index: usize,
    pub weight: Option<(u32, u32)>,
    pub target_id: u32,
    pub kind: PassKind,
    pub layer_id: Option<String>,
    pub effect_index: Option<usize>,
    pub mask: bool,
    pub dependencies: Vec<usize>,
    pub reads: Vec<Resource>,
    pub writes: Vec<Resource>,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub sample_index: usize,
    pub sample: FrameSample,
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub frame: u64,
    pub instance_path: String,
}

#[derive(Clone, Debug)]
pub struct RenderGraph {
    pub passes: Vec<Pass>,
    pub targets: Vec<Target>,
    pub metadata_reservation_bytes: usize,
}

impl RenderGraph {
    pub fn for_frame(scene: &Scene, frame: u64) -> Result<Self, RenderError> {
        Self::for_frame_backend(scene, frame, Backend::Cpu)
    }

    pub fn for_frame_backend(
        scene: &Scene,
        frame: u64,
        backend: Backend,
    ) -> Result<Self, RenderError> {
        validate(scene)?;
        if frame >= scene.duration_frames {
            return Err(RenderError::FrameOutside {
                frame,
                duration: scene.duration_frames,
            });
        }
        let exposure = scene
            .exposure_plan(frame)
            .map_err(crate::validation_error)?;
        let trees = scene
            .evaluate_exposure(&exposure)
            .map_err(crate::validation_error)?;
        Self::for_trees(
            &trees,
            exposure.enabled,
            backend,
            None,
            scene.audio_envelope_spec().is_some(),
            128 * 1024 * 1024,
        )
    }

    pub(crate) fn for_prepared(
        prepared: &crate::PreparedFrame<'_>,
        backend: Backend,
        metadata_limit: usize,
    ) -> Result<Self, RenderError> {
        Self::for_trees(
            prepared.trees(),
            prepared.is_temporal(),
            backend,
            Some(prepared),
            prepared.has_audio_envelope(),
            metadata_limit,
        )
    }

    fn for_trees(
        trees: &[EvaluatedVisual<'_, FrameSample>],
        temporal: bool,
        backend: Backend,
        prepared: Option<&crate::PreparedFrame<'_>>,
        has_audio_envelope: bool,
        metadata_limit: usize,
    ) -> Result<Self, RenderError> {
        let mut builder = Builder {
            graph: Self {
                passes: Vec::new(),
                targets: Vec::new(),
                metadata_reservation_bytes: 0,
            },
            writers: BTreeMap::new(),
            target: 0,
            next_target: 1,
            sample_index: 0,
            metadata_limit,
            error: None,
        };
        builder.add(
            PassKind::SceneEvaluation,
            None,
            None,
            false,
            &[],
            &[Resource::EvaluatedScene],
        );
        if temporal {
            builder.add(
                PassKind::TemporalClear,
                None,
                None,
                false,
                &[Resource::EvaluatedScene],
                &[Resource::TemporalAccumulator],
            );
        }
        for (sample_index, tree) in trees.iter().enumerate() {
            if builder.error.is_some() {
                break;
            }
            builder.sample_index = sample_index;
            let target = if sample_index == 0 {
                0
            } else {
                let id = builder.next_target;
                builder.next_target += 1;
                id
            };
            builder.target = target;
            if has_audio_envelope {
                // A root-time envelope sample precedes every driven placement for this exposure sample.
                builder.add(
                    PassKind::AudioEnvelopeSample,
                    None,
                    None,
                    false,
                    &[Resource::EvaluatedScene],
                    &[Resource::AudioEnvelopeValue],
                );
                builder.add(
                    PassKind::AudioDriverPlacement,
                    None,
                    None,
                    false,
                    &[Resource::EvaluatedScene, Resource::AudioEnvelopeValue],
                    &[Resource::EvaluatedScene],
                );
            }
            builder.visual(tree, "root", backend, prepared);
            if builder.error.is_some() {
                break;
            }
            if temporal {
                let source = if target == 0 {
                    Resource::LinearAccumulator
                } else {
                    Resource::Target(target, TargetResource::Accumulator)
                };
                builder.add(
                    PassKind::TemporalAdd,
                    None,
                    None,
                    false,
                    &[source, Resource::TemporalAccumulator],
                    &[Resource::TemporalAccumulator],
                );
                builder
                    .graph
                    .passes
                    .last_mut()
                    .expect("added exposure pass")
                    .weight = Some((1, trees.len() as u32));
            }
        }
        builder.target = 0;
        builder.sample_index = 0;
        if temporal {
            builder.add(
                PassKind::TemporalResolve,
                None,
                None,
                false,
                &[Resource::TemporalAccumulator],
                &[Resource::LinearAccumulator],
            );
        }
        if trees
            .first()
            .is_some_and(|tree| tree.visual.pixel_canvas.is_some())
        {
            // The strict root fuses grid selection, palette classification and
            // declared-byte output, replacing the ordinary color transfer pass.
            let palette = builder.palette(None, None, false, backend, false);
            builder.add(
                PassKind::PixelCanvasResolve,
                None,
                None,
                false,
                &[Resource::LinearAccumulator, palette],
                &[Resource::OutputTexture],
            );
        } else {
            builder.add(
                PassKind::ColorEncode,
                None,
                None,
                false,
                &[Resource::LinearAccumulator],
                &[Resource::OutputTexture],
            );
        }
        builder.add(
            PassKind::Readback,
            None,
            None,
            false,
            &[Resource::OutputTexture],
            &[Resource::ReadbackBuffer],
        );
        builder.add(
            PassKind::Frame,
            None,
            None,
            false,
            &[Resource::ReadbackBuffer],
            &[Resource::FrameBytes],
        );
        if let Some(error) = builder.error {
            Err(error)
        } else {
            Ok(builder.graph)
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut writers = BTreeMap::new();
        let targets: BTreeSet<_> = self.targets.iter().map(|target| target.id).collect();
        if targets.len() != self.targets.len() || !targets.contains(&0) {
            return Err("graph target handles must be unique and include the root".into());
        }
        for (index, pass) in self.passes.iter().enumerate() {
            if !targets.contains(&pass.target_id) {
                return Err(format!("pass {index} references an unknown target"));
            }
            if matches!(
                pass.kind,
                PassKind::Paint
                    | PassKind::GlyphFieldPaint
                    | PassKind::MaskPaint
                    | PassKind::EffectSnapshot
                    | PassKind::BackdropSnapshot
                    | PassKind::BlurHorizontal
                    | PassKind::BlurVertical
                    | PassKind::Displacement
                    | PassKind::Kernel
                    | PassKind::BloomExtract
                    | PassKind::PixelGrid
                    | PassKind::AlphaOutline
                    | PassKind::OwnerPixelGridPalette
                    | PassKind::PixelCanvasResolve
            ) && pass
                .reads
                .iter()
                .any(|resource| pass.writes.contains(resource))
            {
                return Err(format!(
                    "pass {index} aliases its sampled source and destination"
                ));
            }
            if matches!(
                pass.kind,
                PassKind::ColorEncode
                    | PassKind::PixelCanvasResolve
                    | PassKind::Readback
                    | PassKind::Frame
            ) && pass.target_id != 0
            {
                return Err(format!("pass {index} encodes or reads back a child target"));
            }
            for resource in pass.reads.iter().chain(&pass.writes) {
                if let Resource::Target(target, _) = resource
                    && !targets.contains(target)
                {
                    return Err(format!("pass {index} references an unknown surface"));
                }
            }
            let mut unique = BTreeSet::new();
            for dependency in &pass.dependencies {
                if *dependency >= index {
                    return Err(format!(
                        "pass {index} depends on a later/self pass {dependency}"
                    ));
                }
                if !unique.insert(*dependency) {
                    return Err(format!("pass {index} repeats dependency {dependency}"));
                }
            }
            for resource in &pass.reads {
                let writer = writers
                    .get(resource)
                    .ok_or_else(|| format!("pass {index} reads uninitialized {resource:?}"))?;
                if !self.depends_on(index, *writer) {
                    return Err(format!(
                        "pass {index} does not depend on writer {writer} of {resource:?}"
                    ));
                }
            }
            for resource in &pass.writes {
                if let Some(writer) = writers.get(resource)
                    && !self.depends_on(index, *writer)
                {
                    return Err(format!(
                        "pass {index} races writer {writer} of {resource:?}"
                    ));
                }
                writers.insert(*resource, index);
            }
        }
        let encodes = self
            .passes
            .iter()
            .filter(|pass| {
                matches!(
                    pass.kind,
                    PassKind::ColorEncode | PassKind::PixelCanvasResolve
                )
            })
            .count();
        if encodes != 1 {
            return Err("graph requires exactly one root color or pixel-canvas resolve".into());
        }
        for kind in [PassKind::Readback, PassKind::Frame] {
            if self.passes.iter().filter(|pass| pass.kind == kind).count() != 1 {
                return Err(format!("graph requires exactly one root {kind:?}"));
            }
        }
        if self
            .passes
            .iter()
            .any(|pass| pass.kind == PassKind::PixelCanvasResolve)
            && self.passes.iter().any(|pass| {
                matches!(
                    pass.kind,
                    PassKind::TemporalClear | PassKind::TemporalAdd | PassKind::TemporalResolve
                )
            })
        {
            return Err("strict pixel-canvas resolve cannot follow temporal integration".into());
        }
        let additions: Vec<_> = self
            .passes
            .iter()
            .filter(|pass| pass.kind == PassKind::TemporalAdd)
            .collect();
        if !additions.is_empty() {
            let count = additions.len();
            if !(2..=16).contains(&count)
                || self
                    .passes
                    .iter()
                    .filter(|p| p.kind == PassKind::TemporalClear)
                    .count()
                    != 1
                || self
                    .passes
                    .iter()
                    .filter(|p| p.kind == PassKind::TemporalResolve)
                    .count()
                    != 1
            {
                return Err(
                    "exposure graph requires2–16 additions, one clear and one resolve".into(),
                );
            }
            let mut indices = BTreeSet::new();
            let mut previous = None;
            for pass in additions {
                let target = self
                    .targets
                    .iter()
                    .find(|target| target.id == pass.target_id)
                    .expect("target handles validated");
                let instantaneous = if target.id == 0 {
                    Resource::LinearAccumulator
                } else {
                    Resource::Target(target.id, TargetResource::Accumulator)
                };
                if pass.weight != Some((1, count as u32))
                    || pass.writes != [Resource::TemporalAccumulator]
                    || pass.reads != [instantaneous, Resource::TemporalAccumulator]
                    || target.instance_path != "root"
                    || target.sample_index != pass.sample_index
                    || !indices.insert(pass.sample_index)
                    || previous.is_some_and(|sample| sample > target.sample)
                {
                    return Err(
                        "invalid ordered exposure sample, weight or accumulator resource".into(),
                    );
                }
                previous = Some(target.sample);
            }
            if indices != (0..count).collect() {
                return Err("exposure sample indices must be contiguous".into());
            }
            let resolve = self
                .passes
                .iter()
                .find(|p| p.kind == PassKind::TemporalResolve)
                .expect("unique resolve counted");
            let clear = self
                .passes
                .iter()
                .find(|p| p.kind == PassKind::TemporalClear)
                .expect("unique clear counted");
            if resolve.target_id != 0
                || resolve.reads != [Resource::TemporalAccumulator]
                || resolve.writes != [Resource::LinearAccumulator]
                || clear.target_id != 0
                || clear.writes != [Resource::TemporalAccumulator]
            {
                return Err(
                    "exposure clear/resolve must use the distinct root temporal plane".into(),
                );
            }
        } else if self.passes.iter().any(|pass| {
            matches!(
                pass.kind,
                PassKind::TemporalClear | PassKind::TemporalResolve
            ) || pass.weight.is_some()
        }) {
            return Err("identity graph cannot contain partial temporal passes or weights".into());
        }
        if !writers.contains_key(&Resource::FrameBytes) {
            return Err("graph has no final frame".to_owned());
        }
        Ok(())
    }

    fn depends_on(&self, index: usize, writer: usize) -> bool {
        if self.passes[index].dependencies.contains(&writer) {
            return true;
        }
        let mut pending = self.passes[index].dependencies.clone();
        let mut seen = BTreeSet::new();
        while let Some(dependency) = pending.pop() {
            if dependency == writer {
                return true;
            }
            if seen.insert(dependency) {
                pending.extend(self.passes[dependency].dependencies.iter().copied());
            }
        }
        false
    }
}

struct Builder {
    graph: RenderGraph,
    writers: BTreeMap<Resource, usize>,
    target: u32,
    next_target: u32,
    sample_index: usize,
    metadata_limit: usize,
    error: Option<RenderError>,
}

impl Builder {
    fn reserve(&mut self, bytes: usize) -> bool {
        if self.error.is_some() {
            return false;
        }
        if let Some(total) = self
            .graph
            .metadata_reservation_bytes
            .checked_add(bytes)
            .filter(|total| *total <= self.metadata_limit)
        {
            self.graph.metadata_reservation_bytes = total;
            true
        } else {
            self.error = Some(RenderError::ResourceLimit(
                "prepared exposure graph/control metadata (128 MiB shared)",
            ));
            false
        }
    }
    fn visual(
        &mut self,
        tree: &EvaluatedVisual<'_, FrameSample>,
        path: &str,
        backend: Backend,
        prepared: Option<&crate::PreparedFrame<'_>>,
    ) {
        // Reserve Vec growth and writer-map bookkeeping before allocating target/path metadata.
        if !self.reserve(3 * std::mem::size_of::<Target>() + path.len() + 1024) {
            return;
        }
        let target = self.target;
        self.graph.targets.push(Target {
            sample_index: self.sample_index,
            sample: tree.frame,
            id: target,
            width: tree.visual.width,
            height: tree.visual.height,
            frame: tree.frame.floor(),
            instance_path: path.to_owned(),
        });
        self.add(
            PassKind::Clear,
            None,
            None,
            false,
            &[Resource::EvaluatedScene],
            &[Resource::LinearAccumulator],
        );
        for evaluated in &tree.layers {
            if self.error.is_some() {
                return;
            }
            if evaluated
                .rig
                .is_some_and(|rig| rig.source.intentional_singular)
            {
                // The shared evaluator proves this rig part empty, including all masks/effects/children.
                continue;
            }
            let layer = evaluated.layer;
            let key = crate::scoped_layer_key(path, &layer.id);
            if prepared.is_some_and(|frame| frame.layer_is_empty(self.sample_index, &key)) {
                continue;
            }
            if let Some(child) = &evaluated.child {
                let child_target = self.next_target;
                self.next_target += 1;
                self.target = child_target;
                self.visual(child, &key, backend, prepared);
                self.target = target;
                self.add(
                    PassKind::Paint,
                    Some(&key),
                    None,
                    false,
                    &[
                        Resource::Target(child_target, TargetResource::Accumulator),
                        Resource::EvaluatedScene,
                    ],
                    &[Resource::LayerPixels],
                );
            } else if matches!(layer.content, Content::Composition { .. }) {
                // An expired child contributes no source, effects or group alpha.
                continue;
            } else {
                self.content(&layer.content, &key, false, backend);
            }
            for (index, effect) in layer.effects.iter().enumerate() {
                self.effect(effect, &key, index, backend);
            }
            if let Some(mask) = &layer.mask {
                self.content(&mask.content, &key, true, backend);
                self.add(
                    PassKind::MaskApply,
                    Some(&key),
                    None,
                    true,
                    &[Resource::ScratchA, Resource::LayerPixels],
                    &[Resource::LayerPixels],
                );
            }
            if let Some(backdrop) = &layer.backdrop {
                // Glass reads lower siblings in this owner, never the parent's live target.
                self.add(
                    PassKind::BackdropSnapshot,
                    Some(&key),
                    None,
                    false,
                    &[Resource::LinearAccumulator],
                    &[Resource::ScratchA],
                );
                if backdrop.sigma > 0.0 {
                    self.gaussian(
                        &key,
                        None,
                        Resource::ScratchA,
                        Resource::ScratchB,
                        Resource::ScratchA,
                    );
                }
            }
            self.add(
                if layer.backdrop.is_some() {
                    PassKind::BackdropComposite
                } else {
                    PassKind::Composite
                },
                Some(&key),
                None,
                false,
                if layer.backdrop.is_some() {
                    &[
                        Resource::LayerPixels,
                        Resource::LinearAccumulator,
                        Resource::ScratchA,
                    ]
                } else {
                    &[Resource::LayerPixels, Resource::LinearAccumulator]
                },
                &[Resource::LinearAccumulator],
            );
        }
        if target != 0 && tree.visual.pixel_canvas.is_some() {
            // Finish the child's native float surface before its parent samples
            // it. Its grid reads a distinct snapshot, never a neighboring write.
            let palette = self.palette(None, None, false, backend, false);
            self.add(
                PassKind::EffectSnapshot,
                None,
                None,
                false,
                &[Resource::LinearAccumulator],
                &[Resource::ScratchA],
            );
            self.add(
                PassKind::OwnerPixelGridPalette,
                None,
                None,
                false,
                &[Resource::ScratchA, palette],
                &[Resource::LinearAccumulator],
            );
        }
    }

    // Neighborhood filters always read a distinct resource version from their destination.
    fn gaussian(
        &mut self,
        key: &str,
        index: Option<usize>,
        source: Resource,
        middle: Resource,
        output: Resource,
    ) {
        self.add(
            PassKind::BlurHorizontal,
            Some(key),
            index,
            false,
            &[source],
            &[middle],
        );
        self.add(
            PassKind::BlurVertical,
            Some(key),
            index,
            false,
            &[middle],
            &[output],
        );
    }

    fn effect(&mut self, effect: &Effect, key: &str, index: usize, backend: Backend) {
        use Resource::{LayerPixels as L, ScratchA as A, ScratchB as B};
        let i = Some(index);
        match effect {
            Effect::PixelGrid { cell_px, .. } => {
                if *cell_px == [1, 1] {
                    return;
                }
                self.add(PassKind::EffectSnapshot, Some(key), i, false, &[L], &[A]);
                self.add(PassKind::PixelGrid, Some(key), i, false, &[A], &[L]);
            }
            Effect::PaletteQuantize { .. } => {
                let palette = self.palette(Some(key), i, false, backend, false);
                // Classification is pointwise, so its own pixel can be read
                // and replaced safely without a full-target snapshot.
                self.add(
                    PassKind::PaletteQuantize,
                    Some(key),
                    i,
                    false,
                    &[L, palette],
                    &[L],
                );
            }
            Effect::AlphaOutline {
                radius_px, color, ..
            } => {
                if *radius_px == 0 || color[3] == 0.0 {
                    return;
                }
                self.add(PassKind::EffectSnapshot, Some(key), i, false, &[L], &[A]);
                self.add(PassKind::AlphaOutline, Some(key), i, false, &[A], &[L]);
            }
            Effect::Blur { sigma } | Effect::Glow { sigma, .. } => {
                if *sigma == 0.0 {
                    return;
                }
                self.gaussian(key, i, L, A, B);
                if matches!(effect, Effect::Blur { .. }) {
                    self.add(PassKind::BlurCommit, Some(key), i, false, &[B], &[L]);
                } else {
                    self.add(PassKind::GlowComposite, Some(key), i, false, &[B, L], &[L]);
                }
            }
            Effect::DropShadow { sigma, color, .. } => {
                if color[3] == 0.0 {
                    return;
                }
                if *sigma > 0.0 {
                    self.gaussian(key, i, L, A, B);
                } else {
                    self.add(PassKind::EffectSnapshot, Some(key), i, false, &[L], &[B]);
                }
                self.add(
                    PassKind::ShadowComposite,
                    Some(key),
                    i,
                    false,
                    &[L, B],
                    &[L],
                );
            }
            Effect::Bloom {
                sigma, intensity, ..
            } => {
                if *intensity == 0.0 {
                    return;
                }
                self.add(PassKind::BloomExtract, Some(key), i, false, &[L], &[A]);
                if *sigma > 0.0 {
                    self.gaussian(key, i, A, B, A);
                }
                self.add(PassKind::BloomComposite, Some(key), i, false, &[L, A], &[L]);
            }
            Effect::Grain { amount, .. } => {
                if *amount > 0.0 {
                    self.add(PassKind::Grain, Some(key), i, false, &[L], &[L]);
                }
            }
            Effect::Displacement { amplitude_px, .. } => {
                if *amplitude_px == [0.0, 0.0] {
                    return;
                }
                self.add(PassKind::EffectSnapshot, Some(key), i, false, &[L], &[A]);
                self.add(PassKind::Displacement, Some(key), i, false, &[A], &[L]);
            }
            Effect::Kernel { .. } => {
                self.add(PassKind::EffectSnapshot, Some(key), i, false, &[L], &[A]);
                self.add(PassKind::Kernel, Some(key), i, false, &[A], &[L]);
            }
        }
    }

    fn palette(
        &mut self,
        layer: Option<&str>,
        effect_index: Option<usize>,
        mask: bool,
        backend: Backend,
        indexed: bool,
    ) -> Resource {
        // Prepared lookup entries are immutable authored data. GPU residency is
        // distinct from the CPU table and never represents a rendered frame.
        self.add(
            PassKind::PalettePrepare,
            layer,
            effect_index,
            mask,
            if indexed {
                &[Resource::EvaluatedScene, Resource::DecodedAsset]
            } else {
                &[Resource::EvaluatedScene]
            },
            &[Resource::PreparedPalette],
        );
        if backend == Backend::Gpu {
            self.add(
                PassKind::PaletteUpload,
                layer,
                effect_index,
                mask,
                &[Resource::PreparedPalette],
                &[Resource::PaletteTable],
            );
            Resource::PaletteTable
        } else {
            Resource::PreparedPalette
        }
    }

    fn content(&mut self, content: &Content, layer: &str, mask: bool, backend: Backend) {
        let source = match content {
            Content::Scene3d { .. }
            | Content::Scene3dTextured { .. }
            | Content::Scene3dAsset(_) => {
                self.add(
                    PassKind::Native3dPrepare,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene],
                    &[Resource::PreparedNative3d],
                );
                // CPU and GPU each produce their own linear viewport from the admitted triangles.
                self.add(
                    PassKind::Native3dRender,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::PreparedNative3d],
                    &[Resource::Native3dViewport],
                );
                Resource::Native3dViewport
            }
            Content::GlyphField { .. } => {
                // Only immutable scalar samples and evaluated circle metadata cross this boundary.
                self.add(
                    PassKind::GlyphFieldPrepare,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene],
                    &[Resource::PreparedGlyphField],
                );
                let metadata = if backend == Backend::Gpu {
                    self.add(
                        PassKind::GlyphFieldUpload,
                        Some(layer),
                        None,
                        mask,
                        &[Resource::PreparedGlyphField],
                        &[Resource::GlyphFieldMetadata],
                    );
                    Resource::GlyphFieldMetadata
                } else {
                    Resource::PreparedGlyphField
                };
                self.add(
                    PassKind::GlyphFieldPaint,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene, metadata],
                    &[if mask {
                        Resource::ScratchA
                    } else {
                        Resource::LayerPixels
                    }],
                );
                return;
            }
            Content::BrushStroke { .. } => {
                // These are centerline/dab/bin metadata, never CPU-painted GPU coverage.
                self.add(
                    PassKind::BrushPrepare,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene],
                    &[Resource::PreparedBrush],
                );
                let metadata = if backend == Backend::Gpu {
                    self.add(
                        PassKind::BrushUpload,
                        Some(layer),
                        None,
                        mask,
                        &[Resource::PreparedBrush],
                        &[Resource::BrushMetadata],
                    );
                    Resource::BrushMetadata
                } else {
                    Resource::PreparedBrush
                };
                self.add(
                    PassKind::BrushPaint,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene, metadata],
                    &[if mask {
                        Resource::ScratchA
                    } else {
                        Resource::LayerPixels
                    }],
                );
                return;
            }
            Content::IndexedImage { .. } => {
                self.add(
                    PassKind::IndexedAssetDecode,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene],
                    &[Resource::DecodedAsset],
                );
                let indices = if backend == Backend::Gpu {
                    self.add(
                        PassKind::IndexedAssetUpload,
                        Some(layer),
                        None,
                        mask,
                        &[Resource::DecodedAsset],
                        &[Resource::IndexBytes],
                    );
                    Resource::IndexBytes
                } else {
                    Resource::DecodedAsset
                };
                let palette = self.palette(Some(layer), None, mask, backend, true);
                let (kind, target) = if mask {
                    (PassKind::MaskPaint, Resource::ScratchA)
                } else {
                    (PassKind::Paint, Resource::LayerPixels)
                };
                self.add(
                    kind,
                    Some(layer),
                    None,
                    mask,
                    &[indices, palette, Resource::EvaluatedScene],
                    &[target],
                );
                return;
            }
            // The analytic field is evaluated directly in linear paint from bounded circle metadata.
            Content::LiquidField { .. } => Resource::EvaluatedScene,
            Content::Composition { .. } => {
                unreachable!("composition source must be an isolated target")
            }
            Content::Rect { .. }
            | Content::Circle { .. }
            | Content::Particles { .. }
            | Content::Vector { .. } => {
                self.add(
                    PassKind::Vector,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene],
                    &[Resource::CoverageTexture],
                );
                Resource::CoverageTexture
            }
            Content::Text { .. } => {
                self.add(
                    PassKind::Text,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene],
                    &[Resource::CoverageTexture],
                );
                Resource::CoverageTexture
            }
            // Source regions still require the original decoded PNG and GPU upload.
            Content::Svg { .. }
            | Content::Image { .. }
            | Content::ImageRegion { .. }
            | Content::VideoClip { .. } => {
                self.add(
                    PassKind::AssetDecode,
                    Some(layer),
                    None,
                    mask,
                    &[Resource::EvaluatedScene],
                    &[Resource::DecodedAsset],
                );
                if backend == Backend::Gpu {
                    self.add(
                        PassKind::AssetUpload,
                        Some(layer),
                        None,
                        mask,
                        &[Resource::DecodedAsset],
                        &[Resource::AssetPixels],
                    );
                    Resource::AssetPixels
                } else {
                    Resource::DecodedAsset
                }
            }
        };
        let (kind, target) = if mask {
            (PassKind::MaskPaint, Resource::ScratchA)
        } else {
            (PassKind::Paint, Resource::LayerPixels)
        };
        self.add(
            kind,
            Some(layer),
            None,
            mask,
            &[source, Resource::EvaluatedScene],
            &[target],
        );
    }

    fn add(
        &mut self,
        kind: PassKind,
        layer: Option<&str>,
        effect_index: Option<usize>,
        mask: bool,
        reads: &[Resource],
        writes: &[Resource],
    ) {
        // Capacity-growth headroom also covers transient dependency sets and resource versions.
        let bytes = 3 * std::mem::size_of::<Pass>()
            + layer.map_or(0, str::len)
            + (reads.len() + writes.len()) * 2 * std::mem::size_of::<Resource>()
            + (reads.len() + writes.len() + 1) * 64;
        if !self.reserve(bytes) {
            return;
        }
        let map = |resource: &Resource| -> Resource {
            if self.target == 0 {
                return *resource;
            }
            let kind = match resource {
                Resource::LinearAccumulator => TargetResource::Accumulator,
                Resource::CoverageTexture => TargetResource::Coverage,
                Resource::DecodedAsset => TargetResource::DecodedAsset,
                Resource::AssetPixels => TargetResource::AssetPixels,
                Resource::PreparedPalette => TargetResource::PreparedPalette,
                Resource::PreparedBrush => TargetResource::PreparedBrush,
                Resource::PreparedGlyphField => TargetResource::PreparedGlyphField,
                Resource::PreparedNative3d => TargetResource::PreparedNative3d,
                Resource::LayerPixels => TargetResource::Layer,
                Resource::ScratchA => TargetResource::ScratchA,
                Resource::ScratchB => TargetResource::ScratchB,
                _ => return *resource,
            };
            Resource::Target(self.target, kind)
        };
        let reads: Vec<_> = reads.iter().map(map).collect();
        let writes: Vec<_> = writes.iter().map(map).collect();
        let index = self.graph.passes.len();
        let mut dependencies = BTreeSet::new();
        if index > 0 {
            dependencies.insert(index - 1);
        }
        // Every reused physical buffer depends directly on its latest reader/writer sequence.
        for resource in reads.iter().chain(&writes) {
            if let Some(writer) = self.writers.get(resource) {
                dependencies.insert(*writer);
            }
        }
        self.graph.passes.push(Pass {
            sample_index: self.sample_index,
            weight: None,
            target_id: self.target,
            kind,
            layer_id: layer.map(str::to_owned),
            effect_index,
            mask,
            dependencies: dependencies.into_iter().collect(),
            reads: reads.to_vec(),
            writes: writes.to_vec(),
        });
        for resource in &writes {
            self.writers.insert(*resource, index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_field_metadata_is_global_across_nested_source_and_mask_consumers() {
        let source = serde_json::json!({"type":"glyph_field","field":{
            "glyph":{"text":"O","font":"body","size":12,"max_width":40,
                "alpha_threshold":128,"texel_size":1,"distance_range":8},
            "blobs":[{"center":[18,15],"radius":4}],"operation":"union",
            "smoothness":1,"soft_edge":1}});
        let leaf = serde_json::json!({"id":"glyph","content":source,
            "color":[1,1,1,1],"mask":{"content":source,"invert":true}});
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":14,"name":"glyph scalar dependencies","width":96,"height":64,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,
            "background":[0,0,0,1],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"}],
            "layers":[leaf,{"id":"instance","content":{"type":"composition",
                "composition":"child"},"color":[1,1,1,1]}],
            "compositions":[{"id":"child","width":48,"height":32,
                "duration_frames":2,"background":[0,0,0,0],"layers":[leaf]}]}))
        .unwrap();
        // Native glyph preparation consumes the actual pinned font, not a fabricated coverage grid.
        let mut inputs = crate::RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            std::sync::Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        let mut renderer = crate::Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let prepared = renderer.prepare_frame(&scene, 0).unwrap();
        for backend in [Backend::Cpu, Backend::Gpu] {
            // This checks the abstract GPU dependency graph without allocating another renderer/device.
            let graph = RenderGraph::for_prepared(&prepared, backend, 128 * 1024 * 1024).unwrap();
            graph.validate().unwrap();
            assert_eq!(graph.targets.len(), 2);
            for kind in [PassKind::GlyphFieldPrepare, PassKind::GlyphFieldPaint] {
                assert_eq!(
                    graph.passes.iter().filter(|pass| pass.kind == kind).count(),
                    4
                );
                assert_eq!(
                    graph
                        .passes
                        .iter()
                        .filter(|pass| pass.kind == kind && pass.mask)
                        .count(),
                    2
                );
            }
            let mut latest_upload = None;
            let mut upload_targets = BTreeSet::new();
            let mut upload_count = 0;
            for (index, pass) in graph.passes.iter().enumerate() {
                let prepared_resource = if pass.target_id == 0 {
                    Resource::PreparedGlyphField
                } else {
                    Resource::Target(pass.target_id, TargetResource::PreparedGlyphField)
                };
                match pass.kind {
                    PassKind::GlyphFieldPrepare => {
                        assert_eq!(pass.writes, [prepared_resource]);
                    }
                    PassKind::GlyphFieldUpload => {
                        assert_eq!(backend, Backend::Gpu);
                        assert_eq!(pass.reads, [prepared_resource]);
                        assert_eq!(pass.writes, [Resource::GlyphFieldMetadata]);
                        if let Some(previous) = latest_upload {
                            // The child target must depend directly on the prior physical slot writer.
                            assert!(pass.dependencies.contains(&previous));
                        }
                        latest_upload = Some(index);
                        upload_count += 1;
                        upload_targets.insert(pass.target_id);
                    }
                    PassKind::GlyphFieldPaint => {
                        let destination = match (pass.target_id, pass.mask) {
                            (0, false) => Resource::LayerPixels,
                            (0, true) => Resource::ScratchA,
                            (target, false) => Resource::Target(target, TargetResource::Layer),
                            (target, true) => Resource::Target(target, TargetResource::ScratchA),
                        };
                        assert_eq!(pass.writes, [destination]);
                        assert_eq!(
                            pass.reads,
                            [
                                Resource::EvaluatedScene,
                                if backend == Backend::Gpu {
                                    Resource::GlyphFieldMetadata
                                } else {
                                    prepared_resource
                                },
                            ]
                        );
                        if backend == Backend::Gpu {
                            assert!(pass.dependencies.contains(&latest_upload.unwrap()));
                        }
                    }
                    _ => {}
                }
            }
            assert_eq!(upload_count, if backend == Backend::Gpu { 4 } else { 0 });
            if backend == Backend::Gpu {
                assert_eq!(upload_targets, BTreeSet::from([0, 1]));
            }
            assert!(!graph.passes.iter().any(|pass| {
                pass.writes.iter().any(|resource| {
                    matches!(
                        resource,
                        Resource::CoverageTexture | Resource::Target(_, TargetResource::Coverage)
                    )
                })
            }));
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::Readback)
                    .count(),
                1 // The single final logical extraction is independent of actual GPU readback counters.
            );
        }
    }

    #[test]
    fn brush_metadata_upload_is_global_and_has_no_coverage_readback_pass() {
        let stroke = serde_json::json!({"source":{"type":"inline","path":{"commands":[
            {"type":"move","to":[2,8]},{"type":"line","to":[14,8]}]}},
            "width":4,"spacing":4,"tip":{"aspect":1,"angle_deg":0,"hardness":1},
            "opacity":0.5,"pigment_variation":0,"jitter":0,"grain":{"amount":0,"cell_size":1},"seed":0});
        let source = serde_json::json!({"type":"brush_stroke","stroke":stroke});
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "schema_version":13,"name":"brush metadata","width":32,"height":24,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,"seed":0,
            "background":[0,0,0,1],"fonts":[],
            "layers":[{"id":"root-brush","color":[1,1,1,1],"content":source,
                "mask":{"content":source,"invert":true}}]}))
        .unwrap();
        for backend in [Backend::Cpu, Backend::Gpu] {
            let graph = RenderGraph::for_frame_backend(&scene, 0, backend).unwrap();
            graph.validate().unwrap();
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::BrushPrepare)
                    .count(),
                2
            );
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::BrushPaint)
                    .count(),
                2
            );
            assert!(
                !graph
                    .passes
                    .iter()
                    .any(|pass| pass.writes.contains(&Resource::CoverageTexture))
            );
            let uploads: Vec<_> = graph
                .passes
                .iter()
                .enumerate()
                .filter(|(_, pass)| pass.kind == PassKind::BrushUpload)
                .collect();
            assert_eq!(uploads.len(), if backend == Backend::Gpu { 2 } else { 0 });
            if backend == Backend::Gpu {
                assert_eq!(uploads[0].1.writes, [Resource::BrushMetadata]);
                assert_eq!(uploads[1].1.writes, [Resource::BrushMetadata]);
                assert!(uploads[1].1.dependencies.contains(&uploads[0].0));
            }
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::Readback)
                    .count(),
                1 // One logical final extraction; physical GPU readbacks have separate diagnostics.
            );
        }
    }

    fn pass(reads: Vec<Resource>, writes: Vec<Resource>) -> Pass {
        Pass {
            sample_index: 0,
            weight: None,
            target_id: 0,
            kind: PassKind::Frame,
            layer_id: None,
            effect_index: None,
            mask: false,
            dependencies: vec![],
            reads,
            writes,
        }
    }

    #[test]
    fn rejects_uninitialized_reads_cycles_and_missing_writer_dependency() {
        let mut graph = RenderGraph {
            metadata_reservation_bytes: 0,
            targets: vec![Target {
                sample_index: 0,
                sample: FrameSample::integer(0),
                id: 0,
                width: 1,
                height: 1,
                frame: 0,
                instance_path: "root".into(),
            }],
            passes: vec![pass(
                vec![Resource::ReadbackBuffer],
                vec![Resource::FrameBytes],
            )],
        };
        assert!(graph.validate().unwrap_err().contains("uninitialized"));
        graph.passes[0].dependencies = vec![0];
        assert!(graph.validate().unwrap_err().contains("later/self"));
        graph.passes[0].dependencies.clear();
        graph.passes[0].reads.clear();
        graph.passes.push(pass(vec![Resource::FrameBytes], vec![]));
        assert!(graph.validate().unwrap_err().contains("does not depend"));
    }

    #[test]
    fn rejects_unordered_reuse_of_mutable_resource() {
        let graph = RenderGraph {
            metadata_reservation_bytes: 0,
            targets: vec![Target {
                sample_index: 0,
                sample: FrameSample::integer(0),
                id: 0,
                width: 1,
                height: 1,
                frame: 0,
                instance_path: "root".into(),
            }],
            passes: vec![
                pass(vec![], vec![Resource::FrameBytes]),
                pass(vec![], vec![Resource::FrameBytes]),
            ],
        };
        assert!(graph.validate().unwrap_err().contains("races"));
    }

    #[test]
    fn v9_graph_versions_neighborhood_inputs_and_keeps_one_root_encode() {
        use serde_json::json;
        let layer = json!({"id":"material","color":[0.3,0.8,0.7,1],
            "content":{"type":"liquid_field","field":{"blobs":[{"center":[6,6],"radius":4}],"smoothness":0,"soft_edge":1}},
            "effects":[{"type":"drop_shadow","offset":[1,2],"sigma":0,"color":[0,0,0,0.5]},
                {"type":"bloom","threshold":0.5,"knee":0.1,"sigma":1,"intensity":0.5},
                {"type":"grain","amount":0.1},
                {"type":"displacement","amplitude_px":[1,1],"cell_size_px":4},
                {"type":"kernel","kernel":"posterize-linear-v1","parameters":[4]}],
            "backdrop":{"sigma":1,"tint":[0.1,0.1,0.1,0.2]}});
        let scene: Scene = serde_json::from_value(json!({"schema_version":9,"name":"resource contract",
            "width":32,"height":32,"fps":{"numerator":60,"denominator":1},"duration_frames":2,"seed":0,
            "background":[0,0,0,1],"fonts":[],"layers":[{"id":"instance","color":[1,1,1,1],"content":{"type":"composition","composition":"child"}}],
            "compositions":[{"id":"child","width":16,"height":16,"duration_frames":2,
                "background":[0,0,0,0],"layers":[layer]}]})).unwrap();
        for backend in [Backend::Cpu, Backend::Gpu] {
            let graph = RenderGraph::for_frame_backend(&scene, 0, backend).unwrap();
            graph.validate().unwrap();
            assert_eq!(graph.targets.len(), 2);
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|p| p.kind == PassKind::ColorEncode)
                    .count(),
                1
            );
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|p| p.kind == PassKind::Readback)
                    .count(),
                1
            );
            // Liquid coverage comes from bounded metadata, not a claimed vector raster or CPU upload.
            assert!(
                !graph
                    .passes
                    .iter()
                    .any(|p| p.kind == PassKind::Vector || p.kind == PassKind::AssetUpload)
            );
            for kind in [
                PassKind::ShadowComposite,
                PassKind::BloomExtract,
                PassKind::BloomComposite,
                PassKind::Grain,
                PassKind::Displacement,
                PassKind::Kernel,
                PassKind::BackdropSnapshot,
                PassKind::BackdropComposite,
            ] {
                assert!(
                    graph
                        .passes
                        .iter()
                        .any(|p| p.kind == kind && p.target_id == 1)
                );
            }
            let backdrop = graph
                .passes
                .iter()
                .find(|p| p.kind == PassKind::BackdropSnapshot)
                .unwrap();
            assert_eq!(
                backdrop.reads,
                vec![Resource::Target(1, TargetResource::Accumulator)]
            );
        }
    }

    #[test]
    fn rejects_neighborhood_passes_that_alias_input_and_output() {
        for kind in [
            PassKind::BlurHorizontal,
            PassKind::BlurVertical,
            PassKind::EffectSnapshot,
            PassKind::BackdropSnapshot,
            PassKind::Displacement,
            PassKind::Kernel,
            PassKind::BloomExtract,
            PassKind::PixelGrid,
            PassKind::AlphaOutline,
            PassKind::OwnerPixelGridPalette,
            PassKind::PixelCanvasResolve,
        ] {
            let mut p = pass(vec![Resource::LayerPixels], vec![Resource::LayerPixels]);
            p.kind = kind;
            let graph = RenderGraph {
                metadata_reservation_bytes: 0,
                targets: vec![Target {
                    sample_index: 0,
                    sample: FrameSample::integer(0),
                    id: 0,
                    width: 1,
                    height: 1,
                    frame: 0,
                    instance_path: "root".into(),
                }],
                passes: vec![p],
            };
            assert!(
                graph.validate().unwrap_err().contains("aliases"),
                "{kind:?}"
            );
        }
    }

    fn pixel_scene(layers: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"schema_version":12,"name":"pixel resource contracts", "width":8,"height":8,
            "fps":{"numerator":60,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
            "fonts":[],"layers":layers})
    }

    #[test]
    fn pixel_effect_graph_omits_identities_and_versions_actual_neighborhood_snapshots() {
        use serde_json::json;
        let scene: Scene = serde_json::from_value(pixel_scene(json!([{
            "id":"sprite","content":{"type":"rect","width":7,"height":5},"color":[1,0.4,0.1,1],
            "effects":[
                {"type":"pixel_grid","cell_px":[1,1],"origin_px":[-7,2],"edge":"clamp"},
                {"type":"alpha_outline","radius_px":0,"color":[1,1,1,1]},
                {"type":"alpha_outline","radius_px":2,"color":[1,1,1,0]},
                {"type":"pixel_grid","cell_px":[3,2],"origin_px":[-1,1]},
                {"type":"palette_quantize","palette":{"colors":[[0,0,0,255],[255,128,0,255]]}},
                {"type":"alpha_outline","radius_px":1,"color":[1,1,1,1],"placement":"both"}
            ]
        }])))
        .unwrap();
        for backend in [Backend::Cpu, Backend::Gpu] {
            let graph = RenderGraph::for_frame_backend(&scene, 0, backend).unwrap();
            graph.validate().unwrap();
            assert!(
                !graph
                    .passes
                    .iter()
                    .any(|pass| pass.effect_index.is_some_and(|index| index < 3))
            );
            let palette = if backend == Backend::Gpu {
                Resource::PaletteTable
            } else {
                Resource::PreparedPalette
            };
            let grid = graph
                .passes
                .iter()
                .position(|pass| pass.kind == PassKind::PixelGrid)
                .unwrap();
            assert_eq!(graph.passes[grid].effect_index, Some(3));
            assert_eq!(graph.passes[grid].reads, [Resource::ScratchA]);
            assert_eq!(graph.passes[grid].writes, [Resource::LayerPixels]);
            assert_eq!(graph.passes[grid - 1].kind, PassKind::EffectSnapshot);
            assert_eq!(graph.passes[grid - 1].reads, [Resource::LayerPixels]);
            assert_eq!(graph.passes[grid - 1].writes, [Resource::ScratchA]);
            let quantize = graph
                .passes
                .iter()
                .position(|pass| pass.kind == PassKind::PaletteQuantize)
                .unwrap();
            assert_eq!(graph.passes[quantize].effect_index, Some(4));
            assert_eq!(
                graph.passes[quantize].reads,
                [Resource::LayerPixels, palette]
            );
            assert_eq!(graph.passes[quantize].writes, [Resource::LayerPixels]);
            let outline = graph
                .passes
                .iter()
                .position(|pass| pass.kind == PassKind::AlphaOutline)
                .unwrap();
            assert_eq!(graph.passes[outline].effect_index, Some(5));
            assert_eq!(graph.passes[outline].reads, [Resource::ScratchA]);
            assert_eq!(graph.passes[outline].writes, [Resource::LayerPixels]);
            assert_eq!(graph.passes[outline - 1].kind, PassKind::EffectSnapshot);
            assert!(grid < quantize && quantize < outline);
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::EffectSnapshot)
                    .count(),
                2
            );
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::PaletteUpload)
                    .count(),
                usize::from(backend == Backend::Gpu)
            );
        }
    }

    #[test]
    fn indexed_source_and_mask_declare_native_indices_and_separate_palette_residency() {
        use serde_json::json;
        let mut value = pixel_scene(json!([{"id":"instance","color":[1,1,1,1],
            "content":{"type":"composition","composition":"native"}}]));
        value["assets"] = json!([{"id":"indices","path":"indices.png","kind":"png"}]);
        value["compositions"] = json!([{"id":"native","width":4,"height":4,"duration_frames":2,
            "background":[0,0,0,0],"layers":[{"id":"sprite","color":[1,1,1,1],
                "content":{"type":"indexed_image","asset":"indices","width":2,"height":2},
                "mask":{"content":{"type":"indexed_image","asset":"indices","width":2,"height":2}}}]}]);
        let scene: Scene = serde_json::from_value(value).unwrap();
        for backend in [Backend::Cpu, Backend::Gpu] {
            let graph = RenderGraph::for_frame_backend(&scene, 0, backend).unwrap();
            graph.validate().unwrap();
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::IndexedAssetDecode)
                    .count(),
                2
            );
            assert!(
                !graph
                    .passes
                    .iter()
                    .any(|pass| matches!(pass.kind, PassKind::AssetUpload | PassKind::Vector))
            );
            let upload_count = if backend == Backend::Gpu { 2 } else { 0 };
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::IndexedAssetUpload)
                    .count(),
                upload_count
            );
            assert_eq!(
                graph
                    .passes
                    .iter()
                    .filter(|pass| pass.kind == PassKind::PaletteUpload)
                    .count(),
                upload_count
            );
            for mask in [false, true] {
                let paint = graph
                    .passes
                    .iter()
                    .find(|pass| {
                        pass.target_id == 1
                            && pass.mask == mask
                            && pass.kind
                                == if mask {
                                    PassKind::MaskPaint
                                } else {
                                    PassKind::Paint
                                }
                    })
                    .unwrap();
                let indices = if backend == Backend::Gpu {
                    Resource::IndexBytes
                } else {
                    Resource::Target(1, TargetResource::DecodedAsset)
                };
                let palette = if backend == Backend::Gpu {
                    Resource::PaletteTable
                } else {
                    Resource::Target(1, TargetResource::PreparedPalette)
                };
                assert_eq!(paint.reads, [indices, palette, Resource::EvaluatedScene]);
                assert_eq!(
                    paint.writes,
                    [Resource::Target(
                        1,
                        if mask {
                            TargetResource::ScratchA
                        } else {
                            TargetResource::Layer
                        }
                    )]
                );
            }
        }
    }

    #[test]
    fn child_pixel_canvas_finishes_before_parent_sampling_and_strict_root_resolves_once() {
        use serde_json::json;
        let canvas = json!({"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,0,0,255]]}});
        let mut value = pixel_scene(json!([{"id":"instance","color":[1,1,1,1],
            "transform":{"scale_x":2,"scale_y":2},"content":{"type":"composition","composition":"native"}}]));
        value["output"] = json!({"pixel_canvas":{"cell_px":[2,2],"palette":{"colors":[[0,0,0,255],[255,0,0,255]]}}});
        value["compositions"] = json!([{"id":"native","width":4,"height":4,"duration_frames":2,
            "pixel_canvas":canvas,"background":[0,0,0,0],"layers":[{"id":"tile","color":[1,0,0,1],
                "content":{"type":"rect","width":4,"height":4}}]}]);
        let scene: Scene = serde_json::from_value(value).unwrap();
        for backend in [Backend::Cpu, Backend::Gpu] {
            let graph = RenderGraph::for_frame_backend(&scene, 0, backend).unwrap();
            graph.validate().unwrap();
            assert!(
                !graph
                    .passes
                    .iter()
                    .any(|pass| pass.kind == PassKind::ColorEncode)
            );
            for kind in [
                PassKind::OwnerPixelGridPalette,
                PassKind::PixelCanvasResolve,
                PassKind::Readback,
                PassKind::Frame,
            ] {
                assert_eq!(
                    graph.passes.iter().filter(|pass| pass.kind == kind).count(),
                    1,
                    "{kind:?}"
                );
            }
            let child_final = graph
                .passes
                .iter()
                .position(|pass| pass.kind == PassKind::OwnerPixelGridPalette)
                .unwrap();
            let parent_paint = graph
                .passes
                .iter()
                .position(|pass| pass.kind == PassKind::Paint && pass.target_id == 0)
                .unwrap();
            assert!(child_final < parent_paint);
            assert!(graph.depends_on(parent_paint, child_final));
            assert_eq!(graph.passes[child_final].target_id, 1);
            assert_eq!(
                graph.passes[child_final - 1].reads,
                [Resource::Target(1, TargetResource::Accumulator)]
            );
            assert_eq!(
                graph.passes[child_final - 1].writes,
                [Resource::Target(1, TargetResource::ScratchA)]
            );
            assert_eq!(
                graph.passes[child_final].writes,
                [Resource::Target(1, TargetResource::Accumulator)]
            );
            let child_palette = if backend == Backend::Gpu {
                Resource::PaletteTable
            } else {
                Resource::Target(1, TargetResource::PreparedPalette)
            };
            assert_eq!(
                graph.passes[child_final].reads,
                [Resource::Target(1, TargetResource::ScratchA), child_palette]
            );
            assert_eq!(
                graph.passes[parent_paint].reads[0],
                Resource::Target(1, TargetResource::Accumulator)
            );
            let strict = graph
                .passes
                .iter()
                .position(|pass| pass.kind == PassKind::PixelCanvasResolve)
                .unwrap();
            let palette = if backend == Backend::Gpu {
                Resource::PaletteTable
            } else {
                Resource::PreparedPalette
            };
            assert_eq!(
                graph.passes[strict].reads,
                [Resource::LinearAccumulator, palette]
            );
            assert_eq!(graph.passes[strict].writes, [Resource::OutputTexture]);
            if backend == Backend::Gpu {
                // The global device slot is restaged after child traversal, so
                // root resolve cannot accidentally read the child's palette.
                let root_upload = graph
                    .passes
                    .iter()
                    .rposition(|pass| pass.kind == PassKind::PaletteUpload)
                    .unwrap();
                assert!(child_final < root_upload && root_upload < strict);
                assert_eq!(graph.passes[root_upload].target_id, 0);
                assert_eq!(graph.passes[root_upload].writes, [Resource::PaletteTable]);
                assert!(graph.depends_on(strict, root_upload));
            }
            let mut child_encode = graph.clone();
            child_encode.passes[strict].target_id = 1;
            assert!(
                child_encode
                    .validate()
                    .unwrap_err()
                    .contains("child target")
            );
            let mut double_encode = graph.clone();
            double_encode
                .passes
                .iter_mut()
                .find(|pass| pass.kind == PassKind::Readback)
                .unwrap()
                .kind = PassKind::ColorEncode;
            assert!(
                double_encode
                    .validate()
                    .unwrap_err()
                    .contains("exactly one root color")
            );
            let mut integrated = graph.clone();
            let mut temporal = pass(
                vec![Resource::EvaluatedScene],
                vec![Resource::TemporalAccumulator],
            );
            temporal.kind = PassKind::TemporalClear;
            temporal.dependencies.push(integrated.passes.len() - 1);
            integrated.passes.push(temporal);
            assert!(
                integrated
                    .validate()
                    .unwrap_err()
                    .contains("cannot follow temporal")
            );
        }
    }

    #[test]
    fn exposure_graph_has_ordered_exact_times_equal_weights_and_one_final_readback() {
        let scene:Scene=serde_json::from_value(serde_json::json!({"schema_version":10,"name":"temporal graph oracle","width":8,"height":8,
            "fps":{"numerator":60,"denominator":1},"duration_frames":3,"background":[0,0,0,0],"fonts":[],"layers":[],
            "output":{"temporal":{"type":"motion_blur","samples":8,"shutter":{"numerator":1,"denominator":1}}}})).unwrap();
        let graph = RenderGraph::for_frame(&scene, 1).unwrap();
        graph.validate().unwrap();
        let exposure = scene.exposure_plan(1).unwrap();
        let trees = scene.evaluate_exposure(&exposure).unwrap();
        assert!(matches!(
            RenderGraph::for_trees(&trees, true, Backend::Cpu, None, false, 0),
            Err(RenderError::ResourceLimit(_))
        ));
        assert_eq!(graph.targets.len(), 8);
        let expected: Vec<_> = (0..8)
            .map(|i| FrameSample::new(0, 9 + 2 * i, 16).unwrap())
            .collect();
        assert_eq!(
            graph.targets.iter().map(|t| t.sample).collect::<Vec<_>>(),
            expected
        );
        for kind in [
            PassKind::TemporalClear,
            PassKind::TemporalResolve,
            PassKind::ColorEncode,
            PassKind::Readback,
            PassKind::Frame,
        ] {
            assert_eq!(
                graph.passes.iter().filter(|p| p.kind == kind).count(),
                1,
                "{kind:?}"
            );
        }
        let add = graph
            .passes
            .iter()
            .position(|p| p.kind == PassKind::TemporalAdd)
            .unwrap();
        assert_eq!(
            graph
                .passes
                .iter()
                .filter(|p| p.kind == PassKind::TemporalAdd)
                .count(),
            8
        );
        let mut bad = graph.clone();
        bad.passes[add].weight = Some((1, 7));
        assert!(bad.validate().is_err());
        let mut bad = graph.clone();
        bad.passes[add].reads = vec![Resource::TemporalAccumulator];
        assert!(bad.validate().is_err());
        let mut bad = graph.clone();
        bad.passes[add].sample_index = 3;
        assert!(bad.validate().is_err());
    }
}
