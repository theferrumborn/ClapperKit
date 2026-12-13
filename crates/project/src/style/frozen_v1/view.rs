//! Borrowed authoring1 projection streams to the caller's serializer without cloning a graph.
// Every live field and variant is matched exhaustively so future runtime changes demand review.
// A later variant must explicitly return S::Error::custom; never add a wildcard or drop state.
// A later field can project to V1 absence only after checking its exact absent identity value.
use serde::{
    Serialize, Serializer,
    ser::{Error as _, SerializeMap, SerializeSeq, SerializeStruct, SerializeTuple},
};
use std::collections::BTreeMap;
pub(super) struct View<'a, T: ?Sized>(pub &'a T);
pub(super) trait V1Serialize {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error>;
}
impl<T: V1Serialize + ?Sized> Serialize for View<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize_v1(serializer)
    }
}
macro_rules! scalars { ($($ty:ty),* $(,)?) => { $(impl V1Serialize for $ty {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> { Serialize::serialize(self, serializer) }
})* }; }
// Only primitive JSON scalars bypass the frozen graph; no mutable DTO is delegated to live Serde.
scalars!(str, String, bool, u8, u16, u32, u64, i64, f32, f64);
impl<T: V1Serialize> V1Serialize for Option<T> {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Some(value) => serializer.serialize_some(&View(value)),
            None => serializer.serialize_none(),
        }
    }
}
impl<T: V1Serialize> V1Serialize for Box<T> {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (**self).serialize_v1(serializer)
    }
}
impl<T: V1Serialize> V1Serialize for Vec<T> {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.len()))?;
        for value in self {
            sequence.serialize_element(&View(value))?;
        }
        sequence.end()
    }
}
impl<T: V1Serialize, const N: usize> V1Serialize for [T; N] {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(N)?;
        for value in self {
            tuple.serialize_element(&View(value))?;
        }
        tuple.end()
    }
}
impl<T: V1Serialize> V1Serialize for BTreeMap<String, T> {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (key, value) in self {
            map.serialize_entry(key, &View(value))?;
        }
        map.end()
    }
}

impl V1Serialize for rve_animation::Affine2 {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_animation::Affine2 { matrix } = self;
        let mut state = serializer.serialize_struct("Affine2", 1)?;
        state.serialize_field("matrix", &View(matrix))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::Asset {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::Asset { id, path, kind } = self;
        let mut state = serializer.serialize_struct("Asset", 3)?;
        state.serialize_field("id", &View(id))?;
        state.serialize_field("path", &View(path))?;
        state.serialize_field("kind", &View(kind))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::AssetKind {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::AssetKind::Svg => serializer.serialize_unit_variant("AssetKind", 0, "svg"),

            rve_scene::AssetKind::Png => serializer.serialize_unit_variant("AssetKind", 1, "png"),

            rve_scene::AssetKind::Clip | rve_scene::AssetKind::Hdr | rve_scene::AssetKind::Glb => {
                Err(S::Error::custom(
                    "authoring 1 does not support clip, HDR or GLB assets",
                ))
            }
        }
    }
}

impl V1Serialize for rve_scene::AudioAsset {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::AudioAsset { id, path } = self;
        let mut state = serializer.serialize_struct("AudioAsset", 2)?;
        state.serialize_field("id", &View(id))?;
        state.serialize_field("path", &View(path))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::AudioTimeline {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::AudioTimeline {
            sample_rate,
            channels,
            assets,
            tracks,
            word_cues,
        } = self;
        let mut state = serializer.serialize_struct("AudioTimeline", 5)?;
        state.serialize_field("sample_rate", &View(sample_rate))?;
        state.serialize_field("channels", &View(channels))?;
        state.serialize_field("assets", &View(assets))?;
        state.serialize_field("tracks", &View(tracks))?;
        state.serialize_field("word_cues", &View(word_cues))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::AudioTrack {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::AudioTrack {
            id,
            asset,
            start_frame,
            end_frame,
            source_start_sample,
            source_end_sample,
            playback_rate,
            transition,
            gain,
            fade_in_samples,
            fade_out_samples,
            looped,
            channel_map,
        } = self;
        if playback_rate.is_some() || transition.is_some() {
            return Err(S::Error::custom(
                "audio playback rate or transition is not representable in authoring v1",
            ));
        }
        let mut state = serializer.serialize_struct("AudioTrack", 11)?;
        state.serialize_field("id", &View(id))?;
        state.serialize_field("asset", &View(asset))?;
        state.serialize_field("start_frame", &View(start_frame))?;
        state.serialize_field("end_frame", &View(end_frame))?;
        state.serialize_field("source_start_sample", &View(source_start_sample))?;
        state.serialize_field("source_end_sample", &View(source_end_sample))?;
        state.serialize_field("gain", &View(gain))?;
        state.serialize_field("fade_in_samples", &View(fade_in_samples))?;
        state.serialize_field("fade_out_samples", &View(fade_out_samples))?;
        state.serialize_field("loop", &View(looped))?;
        state.serialize_field("channel_map", &View(channel_map))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::AudioWordCue {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::AudioWordCue {
            text,
            start_sample,
            end_sample,
        } = self;
        let mut state = serializer.serialize_struct("AudioWordCue", 3)?;
        state.serialize_field("text", &View(text))?;
        state.serialize_field("start_sample", &View(start_sample))?;
        state.serialize_field("end_sample", &View(end_sample))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::BackdropGlass {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::BackdropGlass {
            sigma,
            tint,
            refraction,
        } = self;
        let mut state =
            serializer.serialize_struct("BackdropGlass", 3 - usize::from(refraction.is_none()))?;
        state.serialize_field("sigma", &View(sigma))?;
        state.serialize_field("tint", &View(tint))?;
        if refraction.is_some() {
            state.serialize_field("refraction", &View(refraction))?;
        }
        state.end()
    }
}

impl V1Serialize for super::super::CanvasAxis {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            super::super::CanvasAxis::Width => {
                serializer.serialize_unit_variant("CanvasAxis", 0, "width")
            }

            super::super::CanvasAxis::Height => {
                serializer.serialize_unit_variant("CanvasAxis", 1, "height")
            }
        }
    }
}

impl V1Serialize for super::super::Capability {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            super::super::Capability::Shapes => {
                serializer.serialize_unit_variant("Capability", 0, "shapes")
            }

            super::super::Capability::Vectors => {
                serializer.serialize_unit_variant("Capability", 1, "vectors")
            }

            super::super::Capability::Text => {
                serializer.serialize_unit_variant("Capability", 2, "text")
            }

            super::super::Capability::ClusterMotion => {
                serializer.serialize_unit_variant("Capability", 3, "cluster_motion")
            }

            super::super::Capability::Karaoke => {
                serializer.serialize_unit_variant("Capability", 4, "karaoke")
            }

            super::super::Capability::NestedComposition => {
                serializer.serialize_unit_variant("Capability", 5, "nested_composition")
            }

            super::super::Capability::Camera2d5 => {
                serializer.serialize_unit_variant("Capability", 6, "camera2d5")
            }

            super::super::Capability::Rigs => {
                serializer.serialize_unit_variant("Capability", 7, "rigs")
            }

            super::super::Capability::Particles => {
                serializer.serialize_unit_variant("Capability", 8, "particles")
            }

            super::super::Capability::Materials => {
                serializer.serialize_unit_variant("Capability", 9, "materials")
            }

            super::super::Capability::LiquidFields => {
                serializer.serialize_unit_variant("Capability", 10, "liquid_fields")
            }

            super::super::Capability::TemporalExposure => {
                serializer.serialize_unit_variant("Capability", 11, "temporal_exposure")
            }

            super::super::Capability::ColorTokens => {
                serializer.serialize_unit_variant("Capability", 12, "color_tokens")
            }

            super::super::Capability::ContentSubstitution => {
                serializer.serialize_unit_variant("Capability", 13, "content_substitution")
            }

            super::super::Capability::DataCharts => {
                serializer.serialize_unit_variant("Capability", 14, "data_charts")
            }

            super::super::Capability::TransformTracks => {
                serializer.serialize_unit_variant("Capability", 15, "transform_tracks")
            }

            super::super::Capability::Images => {
                serializer.serialize_unit_variant("Capability", 16, "images")
            }

            super::super::Capability::Svg => {
                serializer.serialize_unit_variant("Capability", 17, "svg")
            }

            super::super::Capability::LineBoil => {
                serializer.serialize_unit_variant("Capability", 18, "line_boil")
            }

            super::super::Capability::BrushPaint => {
                serializer.serialize_unit_variant("Capability", 19, "brush_paint")
            }

            super::super::Capability::AlphaOutline => {
                serializer.serialize_unit_variant("Capability", 20, "alpha_outline")
            }

            super::super::Capability::PixelSampling => {
                serializer.serialize_unit_variant("Capability", 21, "pixel_sampling")
            }

            super::super::Capability::PaletteCycle => {
                serializer.serialize_unit_variant("Capability", 22, "palette_cycle")
            }

            super::super::Capability::AudioEnvelopeDriver => {
                serializer.serialize_unit_variant("Capability", 23, "audio_envelope_driver")
            }

            super::super::Capability::GlyphDistanceField => {
                serializer.serialize_unit_variant("Capability", 24, "glyph_distance_field")
            }

            super::super::Capability::Native3d => {
                serializer.serialize_unit_variant("Capability", 25, "native3d")
            }

            super::super::Capability::ProceduralTexture => {
                serializer.serialize_unit_variant("Capability", 26, "procedural_texture")
            }
        }
    }
}

impl V1Serialize for rve_scene::ClusterAnchor {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::ClusterAnchor::BaselineCenter => {
                serializer.serialize_unit_variant("ClusterAnchor", 0, "baseline_center")
            }

            rve_scene::ClusterAnchor::InkCenter => {
                serializer.serialize_unit_variant("ClusterAnchor", 1, "ink_center")
            }
        }
    }
}

impl V1Serialize for rve_scene::ClusterOrder {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::ClusterOrder::Logical => {
                serializer.serialize_unit_variant("ClusterOrder", 0, "logical")
            }

            rve_scene::ClusterOrder::VisualLeftToRight => {
                serializer.serialize_unit_variant("ClusterOrder", 1, "visual_left_to_right")
            }

            rve_scene::ClusterOrder::VisualRightToLeft => {
                serializer.serialize_unit_variant("ClusterOrder", 2, "visual_right_to_left")
            }
        }
    }
}

impl V1Serialize for super::super::ColorExpr {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            super::super::ColorExpr::Literal { value } => {
                let mut state = serializer.serialize_struct("ColorExpr", 2)?;
                state.serialize_field("type", "literal")?;
                state.serialize_field("value", &View(value))?;
                state.end()
            }

            super::super::ColorExpr::Token { name } => {
                let mut state = serializer.serialize_struct("ColorExpr", 2)?;
                state.serialize_field("type", "token")?;
                state.serialize_field("name", &View(name))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::Content {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::Content::Scene3d { .. }
            | rve_scene::Content::Scene3dTextured { .. }
            | rve_scene::Content::Scene3dAsset(_) => {
                // The frozen authoring format cannot represent native 3D sources.
                Err(S::Error::custom("authoring 1 does not support scene3d"))
            }
            rve_scene::Content::VideoClip { .. } => {
                // The frozen authoring format predates clip sources.
                Err(S::Error::custom("authoring 1 does not support video_clip"))
            }
            rve_scene::Content::ImageRegion { .. } => {
                // The frozen recipe cannot represent a source rectangle, including in masks.
                Err(S::Error::custom(
                    "authoring 1 does not support image_region",
                ))
            }
            rve_scene::Content::GlyphField { field: _field } => {
                // Frozen source admission must visit even empty or dormant live mask geometry.
                Err(S::Error::custom("authoring 1 does not support glyph_field"))
            }
            rve_scene::Content::BrushStroke { stroke: _stroke } => {
                // Frozen serialization visits masks and dormant recipe nodes before expansion.
                Err(S::Error::custom(
                    "authoring 1 does not support brush_stroke",
                ))
            }
            rve_scene::Content::IndexedImage {
                asset: _asset,
                width: _width,
                height: _height,
                palette: _palette,
            } => {
                // A new live variant cannot silently acquire authoring1 syntax through masks.
                Err(S::Error::custom(
                    "authoring 1 does not support indexed_image",
                ))
            }

            rve_scene::Content::LiquidField { field } => {
                let mut state = serializer.serialize_struct("Content", 2)?;
                state.serialize_field("type", "liquid_field")?;
                state.serialize_field("field", &View(field))?;
                state.end()
            }

            rve_scene::Content::Composition { composition } => {
                let mut state = serializer.serialize_struct("Content", 2)?;
                state.serialize_field("type", "composition")?;
                state.serialize_field("composition", &View(composition))?;
                state.end()
            }

            rve_scene::Content::Vector { shape } => {
                let mut state = serializer.serialize_struct("Content", 2)?;
                state.serialize_field("type", "vector")?;
                state.serialize_field("shape", &View(shape))?;
                state.end()
            }

            rve_scene::Content::Rect {
                width,
                height,
                radius,
            } => {
                let mut state = serializer.serialize_struct("Content", 4)?;
                state.serialize_field("type", "rect")?;
                state.serialize_field("width", &View(width))?;
                state.serialize_field("height", &View(height))?;
                state.serialize_field("radius", &View(radius))?;
                state.end()
            }

            rve_scene::Content::Circle { radius } => {
                let mut state = serializer.serialize_struct("Content", 2)?;
                state.serialize_field("type", "circle")?;
                state.serialize_field("radius", &View(radius))?;
                state.end()
            }

            rve_scene::Content::Text {
                text,
                font,
                size,
                max_width,
            } => {
                let mut state = serializer.serialize_struct("Content", 5)?;
                state.serialize_field("type", "text")?;
                state.serialize_field("text", &View(text))?;
                state.serialize_field("font", &View(font))?;
                state.serialize_field("size", &View(size))?;
                state.serialize_field("max_width", &View(max_width))?;
                state.end()
            }

            rve_scene::Content::Svg {
                asset,
                width,
                height,
            } => {
                let mut state = serializer.serialize_struct("Content", 4)?;
                state.serialize_field("type", "svg")?;
                state.serialize_field("asset", &View(asset))?;
                state.serialize_field("width", &View(width))?;
                state.serialize_field("height", &View(height))?;
                state.end()
            }

            rve_scene::Content::Image {
                asset,
                width,
                height,
            } => {
                let mut state = serializer.serialize_struct("Content", 4)?;
                state.serialize_field("type", "image")?;
                state.serialize_field("asset", &View(asset))?;
                state.serialize_field("width", &View(width))?;
                state.serialize_field("height", &View(height))?;
                state.end()
            }

            rve_scene::Content::Particles { emitter, radius } => {
                let mut state = serializer.serialize_struct("Content", 3)?;
                state.serialize_field("type", "particles")?;
                state.serialize_field("emitter", &View(emitter))?;
                state.serialize_field("radius", &View(radius))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::DisplacementConfig {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::DisplacementConfig {
            amplitude_px,
            cell_size_px,
            seed,
            hold_frames,
            clock,
            edge,
        } = self;
        let mut state = serializer.serialize_struct("DisplacementConfig", 6)?;
        state.serialize_field("amplitude_px", &View(amplitude_px))?;
        state.serialize_field("cell_size_px", &View(cell_size_px))?;
        state.serialize_field("seed", &View(seed))?;
        state.serialize_field("hold_frames", &View(hold_frames))?;
        state.serialize_field("clock", &View(clock))?;
        state.serialize_field("edge", &View(edge))?;
        state.end()
    }
}

impl V1Serialize for rve_animation::Easing {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_animation::Easing::Linear => {
                let mut state = serializer.serialize_struct("Easing", 1)?;
                state.serialize_field("type", "linear")?;
                state.end()
            }

            rve_animation::Easing::Step => {
                let mut state = serializer.serialize_struct("Easing", 1)?;
                state.serialize_field("type", "step")?;
                state.end()
            }

            rve_animation::Easing::CubicBezier { x1, y1, x2, y2 } => {
                let mut state = serializer.serialize_struct("Easing", 5)?;
                state.serialize_field("type", "cubic_bezier")?;
                state.serialize_field("x1", &View(x1))?;
                state.serialize_field("y1", &View(y1))?;
                state.serialize_field("x2", &View(x2))?;
                state.serialize_field("y2", &View(y2))?;
                state.end()
            }

            rve_animation::Easing::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            } => {
                let mut state = serializer.serialize_struct("Easing", 5)?;
                state.serialize_field("type", "spring")?;
                state.serialize_field("mass", &View(mass))?;
                state.serialize_field("stiffness", &View(stiffness))?;
                state.serialize_field("damping", &View(damping))?;
                state.serialize_field("initial_velocity", &View(initial_velocity))?;
                state.end()
            }

            rve_animation::Easing::Elastic => {
                let mut state = serializer.serialize_struct("Easing", 1)?;
                state.serialize_field("type", "elastic")?;
                state.end()
            }

            rve_animation::Easing::Bounce => {
                let mut state = serializer.serialize_struct("Easing", 1)?;
                state.serialize_field("type", "bounce")?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::Effect {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::Effect::PixelGrid {
                cell_px: _cell_px,
                origin_px: _origin_px,
                edge: _edge,
            } => {
                // Even identity effects are unrepresentable in the frozen source format.
                Err(S::Error::custom("authoring 1 does not support pixel_grid"))
            }
            rve_scene::Effect::PaletteQuantize {
                palette: _palette,
                alpha: _alpha,
            } => Err(S::Error::custom(
                "authoring 1 does not support palette_quantize",
            )),
            rve_scene::Effect::AlphaOutline {
                radius_px: _radius_px,
                threshold: _threshold,
                color: _color,
                placement: _placement,
            } => Err(S::Error::custom(
                "authoring 1 does not support alpha_outline",
            )),
            rve_scene::Effect::Blur { sigma } => {
                let mut state = serializer.serialize_struct("Effect", 2)?;
                state.serialize_field("type", "blur")?;
                state.serialize_field("sigma", &View(sigma))?;
                state.end()
            }

            rve_scene::Effect::Glow {
                sigma,
                color,
                intensity,
            } => {
                let mut state = serializer.serialize_struct("Effect", 4)?;
                state.serialize_field("type", "glow")?;
                state.serialize_field("sigma", &View(sigma))?;
                state.serialize_field("color", &View(color))?;
                state.serialize_field("intensity", &View(intensity))?;
                state.end()
            }

            rve_scene::Effect::DropShadow {
                offset,
                sigma,
                color,
            } => {
                let mut state = serializer.serialize_struct("Effect", 4)?;
                state.serialize_field("type", "drop_shadow")?;
                state.serialize_field("offset", &View(offset))?;
                state.serialize_field("sigma", &View(sigma))?;
                state.serialize_field("color", &View(color))?;
                state.end()
            }

            rve_scene::Effect::Bloom {
                threshold,
                knee,
                sigma,
                intensity,
            } => {
                let mut state = serializer.serialize_struct("Effect", 5)?;
                state.serialize_field("type", "bloom")?;
                state.serialize_field("threshold", &View(threshold))?;
                state.serialize_field("knee", &View(knee))?;
                state.serialize_field("sigma", &View(sigma))?;
                state.serialize_field("intensity", &View(intensity))?;
                state.end()
            }

            rve_scene::Effect::Grain {
                amount,
                seed,
                hold_frames,
                clock,
                chromatic,
            } => {
                let mut state = serializer.serialize_struct("Effect", 6)?;
                state.serialize_field("type", "grain")?;
                state.serialize_field("amount", &View(amount))?;
                state.serialize_field("seed", &View(seed))?;
                state.serialize_field("hold_frames", &View(hold_frames))?;
                state.serialize_field("clock", &View(clock))?;
                state.serialize_field("chromatic", &View(chromatic))?;
                state.end()
            }

            rve_scene::Effect::Displacement {
                amplitude_px,
                cell_size_px,
                seed,
                hold_frames,
                clock,
                edge,
            } => {
                let mut state = serializer.serialize_struct("Effect", 7)?;
                state.serialize_field("type", "displacement")?;
                state.serialize_field("amplitude_px", &View(amplitude_px))?;
                state.serialize_field("cell_size_px", &View(cell_size_px))?;
                state.serialize_field("seed", &View(seed))?;
                state.serialize_field("hold_frames", &View(hold_frames))?;
                state.serialize_field("clock", &View(clock))?;
                state.serialize_field("edge", &View(edge))?;
                state.end()
            }

            rve_scene::Effect::Kernel {
                kernel,
                parameters,
                seed,
                hold_frames,
                clock,
            } => {
                let mut state = serializer.serialize_struct("Effect", 6)?;
                state.serialize_field("type", "kernel")?;
                state.serialize_field("kernel", &View(kernel))?;
                state.serialize_field("parameters", &View(parameters))?;
                state.serialize_field("seed", &View(seed))?;
                state.serialize_field("hold_frames", &View(hold_frames))?;
                state.serialize_field("clock", &View(clock))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::EffectClock {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::EffectClock::Owner => {
                serializer.serialize_unit_variant("EffectClock", 0, "owner")
            }

            rve_scene::EffectClock::Layer => {
                serializer.serialize_unit_variant("EffectClock", 1, "layer")
            }
        }
    }
}

impl V1Serialize for rve_scene::vector::FillRule {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::vector::FillRule::NonZero => {
                serializer.serialize_unit_variant("FillRule", 0, "non_zero")
            }

            rve_scene::vector::FillRule::EvenOdd => {
                serializer.serialize_unit_variant("FillRule", 1, "even_odd")
            }
        }
    }
}

impl V1Serialize for rve_scene::FontAsset {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::FontAsset { id, path, family } = self;
        let mut state = serializer.serialize_struct("FontAsset", 3)?;
        state.serialize_field("id", &View(id))?;
        state.serialize_field("path", &View(path))?;
        state.serialize_field("family", &View(family))?;
        state.end()
    }
}

impl V1Serialize for super::super::FrameExpr {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            super::super::FrameExpr::Frame { frame } => {
                let mut state = serializer.serialize_struct("FrameExpr", 2)?;
                state.serialize_field("type", "frame")?;
                state.serialize_field("frame", &View(frame))?;
                state.end()
            }

            super::super::FrameExpr::Event { name, offset } => {
                let mut state = serializer.serialize_struct("FrameExpr", 3)?;
                state.serialize_field("type", "event")?;
                state.serialize_field("name", &View(name))?;
                state.serialize_field("offset", &View(offset))?;
                state.end()
            }

            super::super::FrameExpr::EndBefore { frames } => {
                let mut state = serializer.serialize_struct("FrameExpr", 2)?;
                state.serialize_field("type", "end_before")?;
                state.serialize_field("frames", &View(frames))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::FrameRate {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::FrameRate {
            numerator,
            denominator,
        } = self;
        let mut state = serializer.serialize_struct("FrameRate", 2)?;
        state.serialize_field("numerator", &View(numerator))?;
        state.serialize_field("denominator", &View(denominator))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::Gradient {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::Gradient::Linear { start, end, stops } => {
                let mut state = serializer.serialize_struct("Gradient", 4)?;
                state.serialize_field("type", "linear")?;
                state.serialize_field("start", &View(start))?;
                state.serialize_field("end", &View(end))?;
                state.serialize_field("stops", &View(stops))?;
                state.end()
            }
            rve_scene::Gradient::LinearSrgb { .. } => Err(serde::ser::Error::custom(
                "sRGB gradients are not part of Compiler1",
            )),

            rve_scene::Gradient::Radial {
                center,
                radius,
                stops,
            } => {
                let mut state = serializer.serialize_struct("Gradient", 4)?;
                state.serialize_field("type", "radial")?;
                state.serialize_field("center", &View(center))?;
                state.serialize_field("radius", &View(radius))?;
                state.serialize_field("stops", &View(stops))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::GradientStop {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::GradientStop { offset, color } = self;
        let mut state = serializer.serialize_struct("GradientStop", 2)?;
        state.serialize_field("offset", &View(offset))?;
        state.serialize_field("color", &View(color))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::Karaoke {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::Karaoke {
            clock,
            bindings,
            mode,
            before_color,
            active_color,
            after_color,
        } = self;
        let mut state = serializer.serialize_struct("Karaoke", 6)?;
        state.serialize_field("clock", &View(clock))?;
        state.serialize_field("bindings", &View(bindings))?;
        state.serialize_field("mode", &View(mode))?;
        state.serialize_field("before_color", &View(before_color))?;
        state.serialize_field("active_color", &View(active_color))?;
        state.serialize_field("after_color", &View(after_color))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::KaraokeClock {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::KaraokeClock::RootAudioWordCues {} => {
                let mut state = serializer.serialize_struct("KaraokeClock", 1)?;
                state.serialize_field("type", "root_audio_word_cues")?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::KaraokeMode {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::KaraokeMode::Step => {
                serializer.serialize_unit_variant("KaraokeMode", 0, "step")
            }

            rve_scene::KaraokeMode::ClusterSweep => {
                serializer.serialize_unit_variant("KaraokeMode", 1, "cluster_sweep")
            }
        }
    }
}

impl V1Serialize for rve_animation::Keyframe {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_animation::Keyframe {
            frame,
            value,
            easing,
        } = self;
        let mut state = serializer.serialize_struct("Keyframe", 3)?;
        state.serialize_field("frame", &View(frame))?;
        state.serialize_field("value", &View(value))?;
        state.serialize_field("easing", &View(easing))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::LayerDepth {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::LayerDepth {
            z,
            screen_space: _,
            keyframes,
        } = self;
        let mut state = serializer.serialize_struct("LayerDepth", 2)?;
        state.serialize_field("z", &View(z))?;
        state.serialize_field("keyframes", &View(keyframes))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::vector::LineCap {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::vector::LineCap::Butt => {
                serializer.serialize_unit_variant("LineCap", 0, "butt")
            }

            rve_scene::vector::LineCap::Round => {
                serializer.serialize_unit_variant("LineCap", 1, "round")
            }

            rve_scene::vector::LineCap::Square => {
                serializer.serialize_unit_variant("LineCap", 2, "square")
            }
        }
    }
}

impl V1Serialize for rve_scene::vector::LineJoin {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::vector::LineJoin::Miter => {
                serializer.serialize_unit_variant("LineJoin", 0, "miter")
            }

            rve_scene::vector::LineJoin::Round => {
                serializer.serialize_unit_variant("LineJoin", 1, "round")
            }

            rve_scene::vector::LineJoin::Bevel => {
                serializer.serialize_unit_variant("LineJoin", 2, "bevel")
            }
        }
    }
}

impl V1Serialize for rve_scene::LiquidBlob {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::LiquidBlob {
            center,
            radius,
            animations,
        } = self;
        let mut state = serializer.serialize_struct("LiquidBlob", 3)?;
        state.serialize_field("center", &View(center))?;
        state.serialize_field("radius", &View(radius))?;
        state.serialize_field("animations", &View(animations))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::LiquidField {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::LiquidField {
            blobs,
            smoothness,
            soft_edge,
        } = self;
        let mut state = serializer.serialize_struct("LiquidField", 3)?;
        state.serialize_field("blobs", &View(blobs))?;
        state.serialize_field("smoothness", &View(smoothness))?;
        state.serialize_field("soft_edge", &View(soft_edge))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::LiquidProperty {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::LiquidProperty::X => {
                serializer.serialize_unit_variant("LiquidProperty", 0, "x")
            }

            rve_scene::LiquidProperty::Y => {
                serializer.serialize_unit_variant("LiquidProperty", 1, "y")
            }

            rve_scene::LiquidProperty::Radius => {
                serializer.serialize_unit_variant("LiquidProperty", 2, "radius")
            }
        }
    }
}

impl V1Serialize for rve_scene::LiquidTrack {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::LiquidTrack {
            property,
            keyframes,
        } = self;
        let mut state = serializer.serialize_struct("LiquidTrack", 2)?;
        state.serialize_field("property", &View(property))?;
        state.serialize_field("keyframes", &View(keyframes))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::Mask {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::Mask {
            content,
            transform,
            animations,
            invert,
        } = self;
        let mut state = serializer.serialize_struct("Mask", 4)?;
        state.serialize_field("content", &View(content))?;
        state.serialize_field("transform", &View(transform))?;
        state.serialize_field("animations", &View(animations))?;
        state.serialize_field("invert", &View(invert))?;
        state.end()
    }
}

impl V1Serialize for rve_animation::MotionPath {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_animation::MotionPath {
            segments,
            transform,
        } = self;
        let mut state = serializer.serialize_struct("MotionPath", 2)?;
        state.serialize_field("segments", &View(segments))?;
        state.serialize_field("transform", &View(transform))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::MotionPathAnimation {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::MotionPathAnimation {
            path,
            start_frame,
            end_frame,
            easing,
            orient_to_path,
        } = self;
        let mut state = serializer.serialize_struct("MotionPathAnimation", 5)?;
        state.serialize_field("path", &View(path))?;
        state.serialize_field("start_frame", &View(start_frame))?;
        state.serialize_field("end_frame", &View(end_frame))?;
        state.serialize_field("easing", &View(easing))?;
        state.serialize_field("orient_to_path", &View(orient_to_path))?;
        state.end()
    }
}

impl V1Serialize for super::super::NumberExpr {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            super::super::NumberExpr::Literal { value } => {
                let mut state = serializer.serialize_struct("NumberExpr", 2)?;
                state.serialize_field("type", "literal")?;
                state.serialize_field("value", &View(value))?;
                state.end()
            }

            super::super::NumberExpr::Parameter { name } => {
                let mut state = serializer.serialize_struct("NumberExpr", 2)?;
                state.serialize_field("type", "parameter")?;
                state.serialize_field("name", &View(name))?;
                state.end()
            }

            super::super::NumberExpr::Canvas { axis, fraction } => {
                let mut state = serializer.serialize_struct("NumberExpr", 3)?;
                state.serialize_field("type", "canvas")?;
                state.serialize_field("axis", &View(axis))?;
                state.serialize_field("fraction", &View(fraction))?;
                state.end()
            }

            super::super::NumberExpr::Ordinal {} => {
                let mut state = serializer.serialize_struct("NumberExpr", 1)?;
                state.serialize_field("type", "ordinal")?;
                state.end()
            }

            super::super::NumberExpr::ItemNumber { field } => {
                let mut state = serializer.serialize_struct("NumberExpr", 2)?;
                state.serialize_field("type", "item_number")?;
                state.serialize_field("field", &View(field))?;
                state.end()
            }

            super::super::NumberExpr::Add { left, right } => {
                let mut state = serializer.serialize_struct("NumberExpr", 3)?;
                state.serialize_field("type", "add")?;
                state.serialize_field("left", &View(left))?;
                state.serialize_field("right", &View(right))?;
                state.end()
            }

            super::super::NumberExpr::Multiply { left, right } => {
                let mut state = serializer.serialize_struct("NumberExpr", 3)?;
                state.serialize_field("type", "multiply")?;
                state.serialize_field("left", &View(left))?;
                state.serialize_field("right", &View(right))?;
                state.end()
            }

            super::super::NumberExpr::Min { left, right } => {
                let mut state = serializer.serialize_struct("NumberExpr", 3)?;
                state.serialize_field("type", "min")?;
                state.serialize_field("left", &View(left))?;
                state.serialize_field("right", &View(right))?;
                state.end()
            }

            super::super::NumberExpr::Max { left, right } => {
                let mut state = serializer.serialize_struct("NumberExpr", 3)?;
                state.serialize_field("type", "max")?;
                state.serialize_field("left", &View(left))?;
                state.serialize_field("right", &View(right))?;
                state.end()
            }

            super::super::NumberExpr::Clamp {
                value,
                minimum,
                maximum,
            } => {
                let mut state = serializer.serialize_struct("NumberExpr", 4)?;
                state.serialize_field("type", "clamp")?;
                state.serialize_field("value", &View(value))?;
                state.serialize_field("minimum", &View(minimum))?;
                state.serialize_field("maximum", &View(maximum))?;
                state.end()
            }

            super::super::NumberExpr::Map {
                value,
                input,
                output,
                clamp,
            } => {
                let mut state = serializer.serialize_struct("NumberExpr", 5)?;
                state.serialize_field("type", "map")?;
                state.serialize_field("value", &View(value))?;
                state.serialize_field("input", &View(input))?;
                state.serialize_field("output", &View(output))?;
                state.serialize_field("clamp", &View(clamp))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for super::super::NumberParameter {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::NumberParameter {
            default,
            minimum,
            maximum,
        } = self;
        let mut state = serializer.serialize_struct("NumberParameter", 3)?;
        state.serialize_field("default", &View(default))?;
        state.serialize_field("minimum", &View(minimum))?;
        state.serialize_field("maximum", &View(maximum))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::OutputDither {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::OutputDither::OrderedBayer8 {} => {
                let mut state = serializer.serialize_struct("OutputDither", 1)?;
                state.serialize_field("type", "ordered_bayer8")?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::OutputSettings {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::OutputSettings {
            dither,
            temporal,
            pixel_canvas,
        } = self;
        // Only exact absence is the old identity; a present new contract must never be discarded.
        if pixel_canvas.is_some() {
            return Err(S::Error::custom(
                "authoring 1 does not support pixel_canvas",
            ));
        }
        let mut state = serializer.serialize_struct(
            "OutputSettings",
            2 - usize::from(dither.is_none()) - usize::from(temporal.is_none()),
        )?;
        if dither.is_some() {
            state.serialize_field("dither", &View(dither))?;
        }
        if temporal.is_some() {
            state.serialize_field("temporal", &View(temporal))?;
        }
        state.end()
    }
}

impl V1Serialize for rve_animation::ParticleEmitter {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_animation::ParticleEmitter {
            seed,
            start_frame,
            interval_frames,
            burst_count,
            lifetime_frames,
            emissions,
            origin,
            position_spread,
            velocity_min,
            velocity_max,
            acceleration,
        } = self;
        let mut state = serializer.serialize_struct("ParticleEmitter", 11)?;
        state.serialize_field("seed", &View(seed))?;
        state.serialize_field("start_frame", &View(start_frame))?;
        state.serialize_field("interval_frames", &View(interval_frames))?;
        state.serialize_field("burst_count", &View(burst_count))?;
        state.serialize_field("lifetime_frames", &View(lifetime_frames))?;
        state.serialize_field("emissions", &View(emissions))?;
        state.serialize_field("origin", &View(origin))?;
        state.serialize_field("position_spread", &View(position_spread))?;
        state.serialize_field("velocity_min", &View(velocity_min))?;
        state.serialize_field("velocity_max", &View(velocity_max))?;
        state.serialize_field("acceleration", &View(acceleration))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::vector::PathCommand {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::vector::PathCommand::Move { to } => {
                let mut state = serializer.serialize_struct("PathCommand", 2)?;
                state.serialize_field("type", "move")?;
                state.serialize_field("to", &View(to))?;
                state.end()
            }

            rve_scene::vector::PathCommand::Line { to } => {
                let mut state = serializer.serialize_struct("PathCommand", 2)?;
                state.serialize_field("type", "line")?;
                state.serialize_field("to", &View(to))?;
                state.end()
            }

            rve_scene::vector::PathCommand::Cubic {
                control1,
                control2,
                to,
            } => {
                let mut state = serializer.serialize_struct("PathCommand", 4)?;
                state.serialize_field("type", "cubic")?;
                state.serialize_field("control1", &View(control1))?;
                state.serialize_field("control2", &View(control2))?;
                state.serialize_field("to", &View(to))?;
                state.end()
            }

            rve_scene::vector::PathCommand::Close {} => {
                let mut state = serializer.serialize_struct("PathCommand", 1)?;
                state.serialize_field("type", "close")?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_animation::PathSegment {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_animation::PathSegment::Line { start, end } => {
                let mut state = serializer.serialize_struct("PathSegment", 3)?;
                state.serialize_field("type", "line")?;
                state.serialize_field("start", &View(start))?;
                state.serialize_field("end", &View(end))?;
                state.end()
            }

            rve_animation::PathSegment::CubicBezier {
                start,
                control1,
                control2,
                end,
            } => {
                let mut state = serializer.serialize_struct("PathSegment", 5)?;
                state.serialize_field("type", "cubic_bezier")?;
                state.serialize_field("start", &View(start))?;
                state.serialize_field("control1", &View(control1))?;
                state.serialize_field("control2", &View(control2))?;
                state.serialize_field("end", &View(end))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_animation::Property {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_animation::Property::X => serializer.serialize_unit_variant("Property", 0, "x"),

            rve_animation::Property::Y => serializer.serialize_unit_variant("Property", 1, "y"),

            rve_animation::Property::ScaleX => {
                serializer.serialize_unit_variant("Property", 2, "scale_x")
            }

            rve_animation::Property::ScaleY => {
                serializer.serialize_unit_variant("Property", 3, "scale_y")
            }

            rve_animation::Property::RotationDegrees => {
                serializer.serialize_unit_variant("Property", 4, "rotation_degrees")
            }

            rve_animation::Property::Opacity => {
                serializer.serialize_unit_variant("Property", 5, "opacity")
            }
        }
    }
}

impl V1Serialize for super::super::RecipeCanvas {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeCanvas { width, height, fps } = self;
        let mut state = serializer.serialize_struct("RecipeCanvas", 3)?;
        state.serialize_field("width", &View(width))?;
        state.serialize_field("height", &View(height))?;
        state.serialize_field("fps", &View(fps))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeContent {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            super::super::RecipeContent::Rect {
                width,
                height,
                radius,
            } => {
                let mut state = serializer.serialize_struct("RecipeContent", 4)?;
                state.serialize_field("type", "rect")?;
                state.serialize_field("width", &View(width))?;
                state.serialize_field("height", &View(height))?;
                state.serialize_field("radius", &View(radius))?;
                state.end()
            }

            super::super::RecipeContent::Circle { radius } => {
                let mut state = serializer.serialize_struct("RecipeContent", 2)?;
                state.serialize_field("type", "circle")?;
                state.serialize_field("radius", &View(radius))?;
                state.end()
            }

            super::super::RecipeContent::Text {
                text,
                font,
                size,
                max_width,
            } => {
                let mut state = serializer.serialize_struct("RecipeContent", 5)?;
                state.serialize_field("type", "text")?;
                state.serialize_field("text", &View(text))?;
                state.serialize_field("font", &View(font))?;
                state.serialize_field("size", &View(size))?;
                state.serialize_field("max_width", &View(max_width))?;
                state.end()
            }

            super::super::RecipeContent::Image {
                asset,
                width,
                height,
            } => {
                let mut state = serializer.serialize_struct("RecipeContent", 4)?;
                state.serialize_field("type", "image")?;
                state.serialize_field("asset", &View(asset))?;
                state.serialize_field("width", &View(width))?;
                state.serialize_field("height", &View(height))?;
                state.end()
            }

            super::super::RecipeContent::Svg {
                asset,
                width,
                height,
            } => {
                let mut state = serializer.serialize_struct("RecipeContent", 4)?;
                state.serialize_field("type", "svg")?;
                state.serialize_field("asset", &View(asset))?;
                state.serialize_field("width", &View(width))?;
                state.serialize_field("height", &View(height))?;
                state.end()
            }

            super::super::RecipeContent::Vector { shape } => {
                let mut state = serializer.serialize_struct("RecipeContent", 2)?;
                state.serialize_field("type", "vector")?;
                state.serialize_field("shape", &View(shape))?;
                state.end()
            }

            super::super::RecipeContent::LiquidField { field } => {
                let mut state = serializer.serialize_struct("RecipeContent", 2)?;
                state.serialize_field("type", "liquid_field")?;
                state.serialize_field("field", &View(field))?;
                state.end()
            }

            super::super::RecipeContent::Particles { emitter, radius } => {
                let mut state = serializer.serialize_struct("RecipeContent", 3)?;
                state.serialize_field("type", "particles")?;
                state.serialize_field("emitter", &View(emitter))?;
                state.serialize_field("radius", &View(radius))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for super::super::RecipeContentInputs {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeContentInputs { text, items } = self;
        let mut state = serializer.serialize_struct("RecipeContentInputs", 2)?;
        state.serialize_field("text", &View(text))?;
        state.serialize_field("items", &View(items))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeDefinition {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeDefinition {
            authoring_version,
            id,
            revision,
            name,
            description,
            parameters,
            required_capabilities,
            background,
            nodes,
        } = self;
        let mut state = serializer.serialize_struct("RecipeDefinition", 9)?;
        state.serialize_field("authoring_version", &View(authoring_version))?;
        state.serialize_field("id", &View(id))?;
        state.serialize_field("revision", &View(revision))?;
        state.serialize_field("name", &View(name))?;
        state.serialize_field("description", &View(description))?;
        state.serialize_field("parameters", &View(parameters))?;
        state.serialize_field("required_capabilities", &View(required_capabilities))?;
        state.serialize_field("background", &View(background))?;
        state.serialize_field("nodes", &View(nodes))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeItem {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeItem { id, text, numbers } = self;
        let mut state = serializer.serialize_struct("RecipeItem", 3)?;
        state.serialize_field("id", &View(id))?;
        state.serialize_field("text", &View(text))?;
        state.serialize_field("numbers", &View(numbers))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeKeyframe {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeKeyframe { at, value, easing } = self;
        let mut state = serializer.serialize_struct("RecipeKeyframe", 3)?;
        state.serialize_field("at", &View(at))?;
        state.serialize_field("value", &View(value))?;
        state.serialize_field("easing", &View(easing))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeLayer {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeLayer {
            role,
            content,
            color,
            transform,
            window,
            animations,
            gradient,
            mask,
            effects,
            motion_path,
            depth,
            text_motion,
            karaoke,
            backdrop,
        } = self;
        let mut state = serializer.serialize_struct(
            "RecipeLayer",
            14 - usize::from(gradient.is_none())
                - usize::from(mask.is_none())
                - usize::from(motion_path.is_none())
                - usize::from(depth.is_none())
                - usize::from(text_motion.is_none())
                - usize::from(karaoke.is_none())
                - usize::from(backdrop.is_none()),
        )?;
        state.serialize_field("role", &View(role))?;
        state.serialize_field("content", &View(content))?;
        state.serialize_field("color", &View(color))?;
        state.serialize_field("transform", &View(transform))?;
        state.serialize_field("window", &View(window))?;
        state.serialize_field("animations", &View(animations))?;
        if gradient.is_some() {
            state.serialize_field("gradient", &View(gradient))?;
        }
        if mask.is_some() {
            state.serialize_field("mask", &View(mask))?;
        }
        state.serialize_field("effects", &View(effects))?;
        if motion_path.is_some() {
            state.serialize_field("motion_path", &View(motion_path))?;
        }
        if depth.is_some() {
            state.serialize_field("depth", &View(depth))?;
        }
        if text_motion.is_some() {
            state.serialize_field("text_motion", &View(text_motion))?;
        }
        if karaoke.is_some() {
            state.serialize_field("karaoke", &View(karaoke))?;
        }
        if backdrop.is_some() {
            state.serialize_field("backdrop", &View(backdrop))?;
        }
        state.end()
    }
}

impl V1Serialize for super::super::RecipeNode {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            super::super::RecipeNode::Layer { layer } => {
                let mut state = serializer.serialize_struct("RecipeNode", 2)?;
                state.serialize_field("type", "layer")?;
                state.serialize_field("layer", &View(layer))?;
                state.end()
            }

            super::super::RecipeNode::Group {
                role,
                transform,
                window,
                animations,
                nodes,
            } => {
                let mut state = serializer.serialize_struct("RecipeNode", 6)?;
                state.serialize_field("type", "group")?;
                state.serialize_field("role", &View(role))?;
                state.serialize_field("transform", &View(transform))?;
                state.serialize_field("window", &View(window))?;
                state.serialize_field("animations", &View(animations))?;
                state.serialize_field("nodes", &View(nodes))?;
                state.end()
            }

            super::super::RecipeNode::ForEach { role, items, nodes } => {
                let mut state = serializer.serialize_struct("RecipeNode", 4)?;
                state.serialize_field("type", "for_each")?;
                state.serialize_field("role", &View(role))?;
                state.serialize_field("items", &View(items))?;
                state.serialize_field("nodes", &View(nodes))?;
                state.end()
            }

            super::super::RecipeNode::BarChart {
                role,
                items,
                value_field,
                bounds,
                domain,
                color,
                gap,
            } => {
                let mut state = serializer.serialize_struct("RecipeNode", 8)?;
                state.serialize_field("type", "bar_chart")?;
                state.serialize_field("role", &View(role))?;
                state.serialize_field("items", &View(items))?;
                state.serialize_field("value_field", &View(value_field))?;
                state.serialize_field("bounds", &View(bounds))?;
                state.serialize_field("domain", &View(domain))?;
                state.serialize_field("color", &View(color))?;
                state.serialize_field("gap", &View(gap))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for super::super::RecipeRect {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeRect {
            x,
            y,
            width,
            height,
        } = self;
        let mut state = serializer.serialize_struct("RecipeRect", 4)?;
        state.serialize_field("x", &View(x))?;
        state.serialize_field("y", &View(y))?;
        state.serialize_field("width", &View(width))?;
        state.serialize_field("height", &View(height))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeRef {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeRef { id, revision } = self;
        let mut state = serializer.serialize_struct("RecipeRef", 2)?;
        state.serialize_field("id", &View(id))?;
        state.serialize_field("revision", &View(revision))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeRequest {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeRequest {
            authoring_version,
            recipe,
            instance_id,
            name,
            canvas,
            timeline,
            content,
            theme,
            parameters,
            seed,
            fonts,
            assets,
            audio,
            output,
        } = self;
        let mut state = serializer.serialize_struct(
            "RecipeRequest",
            14 - usize::from(audio.is_none()) - usize::from(output.is_none()),
        )?;
        state.serialize_field("authoring_version", &View(authoring_version))?;
        state.serialize_field("recipe", &View(recipe))?;
        state.serialize_field("instance_id", &View(instance_id))?;
        state.serialize_field("name", &View(name))?;
        state.serialize_field("canvas", &View(canvas))?;
        state.serialize_field("timeline", &View(timeline))?;
        state.serialize_field("content", &View(content))?;
        state.serialize_field("theme", &View(theme))?;
        state.serialize_field("parameters", &View(parameters))?;
        state.serialize_field("seed", &View(seed))?;
        state.serialize_field("fonts", &View(fonts))?;
        state.serialize_field("assets", &View(assets))?;
        if audio.is_some() {
            state.serialize_field("audio", &View(audio))?;
        }
        if output.is_some() {
            state.serialize_field("output", &View(output))?;
        }
        state.end()
    }
}

impl V1Serialize for super::super::RecipeTimeline {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeTimeline {
            duration_frames,
            events,
        } = self;
        let mut state = serializer.serialize_struct("RecipeTimeline", 2)?;
        state.serialize_field("duration_frames", &View(duration_frames))?;
        state.serialize_field("events", &View(events))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeTrack {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeTrack {
            property,
            keyframes,
        } = self;
        let mut state = serializer.serialize_struct("RecipeTrack", 2)?;
        state.serialize_field("property", &View(property))?;
        state.serialize_field("keyframes", &View(keyframes))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeTransform {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeTransform {
            x,
            y,
            rotation,
            scale_x,
            scale_y,
            opacity,
        } = self;
        let mut state = serializer.serialize_struct("RecipeTransform", 6)?;
        state.serialize_field("x", &View(x))?;
        state.serialize_field("y", &View(y))?;
        state.serialize_field("rotation", &View(rotation))?;
        state.serialize_field("scale_x", &View(scale_x))?;
        state.serialize_field("scale_y", &View(scale_y))?;
        state.serialize_field("opacity", &View(opacity))?;
        state.end()
    }
}

impl V1Serialize for super::super::RecipeWindow {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let super::super::RecipeWindow { start, end } = self;
        let mut state =
            serializer.serialize_struct("RecipeWindow", 2 - usize::from(end.is_none()))?;
        state.serialize_field("start", &View(start))?;
        if end.is_some() {
            state.serialize_field("end", &View(end))?;
        }
        state.end()
    }
}

impl V1Serialize for rve_scene::vector::RevealRange {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::vector::RevealRange { start, end } = self;
        let mut state = serializer.serialize_struct("RevealRange", 2)?;
        state.serialize_field("start", &View(start))?;
        state.serialize_field("end", &View(end))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::SampleEdge {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::SampleEdge::Transparent => {
                serializer.serialize_unit_variant("SampleEdge", 0, "transparent")
            }

            rve_scene::SampleEdge::Clamp => {
                serializer.serialize_unit_variant("SampleEdge", 1, "clamp")
            }
        }
    }
}

impl V1Serialize for rve_scene::ShutterFraction {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::ShutterFraction {
            numerator,
            denominator,
        } = self;
        let mut state = serializer.serialize_struct("ShutterFraction", 2)?;
        state.serialize_field("numerator", &View(numerator))?;
        state.serialize_field("denominator", &View(denominator))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::vector::StrokeStyle {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::vector::StrokeStyle {
            width,
            line_cap,
            line_join,
            miter_limit,
            dash_array,
            dash_offset,
        } = self;
        let mut state = serializer.serialize_struct("StrokeStyle", 6)?;
        state.serialize_field("width", &View(width))?;
        state.serialize_field("line_cap", &View(line_cap))?;
        state.serialize_field("line_join", &View(line_join))?;
        state.serialize_field("miter_limit", &View(miter_limit))?;
        state.serialize_field("dash_array", &View(dash_array))?;
        state.serialize_field("dash_offset", &View(dash_offset))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::TemporalBoundary {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::TemporalBoundary::Clamp => {
                serializer.serialize_unit_variant("TemporalBoundary", 0, "clamp")
            }
        }
    }
}

impl V1Serialize for rve_scene::TemporalOutput {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::TemporalOutput::MotionBlur {
                samples,
                shutter,
                boundary,
            } => {
                let mut state = serializer.serialize_struct("TemporalOutput", 4)?;
                state.serialize_field("type", "motion_blur")?;
                state.serialize_field("samples", &View(samples))?;
                state.serialize_field("shutter", &View(shutter))?;
                state.serialize_field("boundary", &View(boundary))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for super::super::TextExpr {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            super::super::TextExpr::Literal { value } => {
                let mut state = serializer.serialize_struct("TextExpr", 2)?;
                state.serialize_field("type", "literal")?;
                state.serialize_field("value", &View(value))?;
                state.end()
            }

            super::super::TextExpr::Slot { name } => {
                let mut state = serializer.serialize_struct("TextExpr", 2)?;
                state.serialize_field("type", "slot")?;
                state.serialize_field("name", &View(name))?;
                state.end()
            }

            super::super::TextExpr::ItemText { field } => {
                let mut state = serializer.serialize_struct("TextExpr", 2)?;
                state.serialize_field("type", "item_text")?;
                state.serialize_field("field", &View(field))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::TextMotion {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::TextMotion {
            unit,
            order,
            anchor,
            start_frame,
            stagger_frames,
            tracks,
        } = self;
        let mut state = serializer.serialize_struct("TextMotion", 6)?;
        state.serialize_field("unit", &View(unit))?;
        state.serialize_field("order", &View(order))?;
        state.serialize_field("anchor", &View(anchor))?;
        state.serialize_field("start_frame", &View(start_frame))?;
        state.serialize_field("stagger_frames", &View(stagger_frames))?;
        state.serialize_field("tracks", &View(tracks))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::TextMotionUnit {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::TextMotionUnit::ShapedCluster => {
                serializer.serialize_unit_variant("TextMotionUnit", 0, "shaped_cluster")
            }
        }
    }
}

impl V1Serialize for rve_animation::Track {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_animation::Track {
            property,
            keyframes,
        } = self;
        let mut state = serializer.serialize_struct("Track", 2)?;
        state.serialize_field("property", &View(property))?;
        state.serialize_field("keyframes", &View(keyframes))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::Transform {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::Transform {
            x,
            y,
            scale_x,
            scale_y,
            rotation_degrees,
            opacity,
            anchor,
        } = self;
        // Reject fields outside the frozen wire contract instead of silently dropping them.
        if anchor.is_some() {
            return Err(S::Error::custom(
                "authoring 1 does not support transform anchors",
            ));
        }
        let mut state = serializer.serialize_struct("Transform", 6)?;
        state.serialize_field("x", &View(x))?;
        state.serialize_field("y", &View(y))?;
        state.serialize_field("scale_x", &View(scale_x))?;
        state.serialize_field("scale_y", &View(scale_y))?;
        state.serialize_field("rotation_degrees", &View(rotation_degrees))?;
        state.serialize_field("opacity", &View(opacity))?;
        state.end()
    }
}

#[cfg(test)]
mod transform_anchor_tests {
    use super::View;

    #[test]
    fn authoring1_rejects_a_transform_anchor_instead_of_losing_it() {
        let mut transform = rve_scene::Transform::default();
        // Legacy output remains byte-compatible when no anchor was authored.
        let legacy = serde_json::to_value(View(&transform)).unwrap();
        assert!(legacy.get("anchor").is_none());
        transform.anchor = Some([3.0, 4.0]);
        let error = serde_json::to_value(View(&transform)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not support transform anchors")
        );
    }
}

impl V1Serialize for rve_scene::VectorMorph {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::VectorMorph { target, keyframes } = self;
        let mut state = serializer.serialize_struct("VectorMorph", 2)?;
        state.serialize_field("target", &View(target))?;
        state.serialize_field("keyframes", &View(keyframes))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::VectorMorphKeyframe {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::VectorMorphKeyframe {
            frame,
            progress,
            easing,
        } = self;
        let mut state = serializer.serialize_struct("VectorMorphKeyframe", 3)?;
        state.serialize_field("frame", &View(frame))?;
        state.serialize_field("progress", &View(progress))?;
        state.serialize_field("easing", &View(easing))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::vector::VectorPath {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::vector::VectorPath {
            commands,
            fill_rule,
        } = self;
        let mut state = serializer.serialize_struct("VectorPath", 2)?;
        state.serialize_field("commands", &View(commands))?;
        state.serialize_field("fill_rule", &View(fill_rule))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::VectorReveal {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::VectorReveal { keyframes } = self;
        let mut state = serializer.serialize_struct("VectorReveal", 1)?;
        state.serialize_field("keyframes", &View(keyframes))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::VectorRevealKeyframe {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::VectorRevealKeyframe {
            frame,
            range,
            easing,
        } = self;
        let mut state = serializer.serialize_struct("VectorRevealKeyframe", 3)?;
        state.serialize_field("frame", &View(frame))?;
        state.serialize_field("range", &View(range))?;
        state.serialize_field("easing", &View(easing))?;
        state.end()
    }
}

impl V1Serialize for rve_scene::VectorShape {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::VectorShape {
            source,
            fill,
            stroke,
            reveal,
            morph,
        } = self;
        let mut state = serializer.serialize_struct(
            "VectorShape",
            5 - usize::from(stroke.is_none())
                - usize::from(reveal.is_none())
                - usize::from(morph.is_none()),
        )?;
        state.serialize_field("source", &View(source))?;
        state.serialize_field("fill", &View(fill))?;
        if stroke.is_some() {
            state.serialize_field("stroke", &View(stroke))?;
        }
        if reveal.is_some() {
            state.serialize_field("reveal", &View(reveal))?;
        }
        if morph.is_some() {
            state.serialize_field("morph", &View(morph))?;
        }
        state.end()
    }
}

impl V1Serialize for rve_scene::VectorSource {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            rve_scene::VectorSource::Inline { path } => {
                let mut state = serializer.serialize_struct("VectorSource", 2)?;
                state.serialize_field("type", "inline")?;
                state.serialize_field("path", &View(path))?;
                state.end()
            }

            rve_scene::VectorSource::SvgPath { asset, path_id } => {
                let mut state = serializer.serialize_struct("VectorSource", 3)?;
                state.serialize_field("type", "svg_path")?;
                state.serialize_field("asset", &View(asset))?;
                state.serialize_field("path_id", &View(path_id))?;
                state.end()
            }
        }
    }
}

impl V1Serialize for rve_scene::WordBinding {
    fn serialize_v1<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let rve_scene::WordBinding {
            cue_index,
            byte_start,
            byte_end,
        } = self;
        let mut state = serializer.serialize_struct("WordBinding", 3)?;
        state.serialize_field("cue_index", &View(cue_index))?;
        state.serialize_field("byte_start", &View(byte_start))?;
        state.serialize_field("byte_end", &View(byte_end))?;
        state.end()
    }
}

#[cfg(test)]
mod audio_rate_tests {
    use super::View;

    #[test]
    fn frozen_authoring_rejects_a_rate_it_cannot_represent() {
        let mut track: rve_scene::AudioTrack = serde_json::from_value(serde_json::json!({
            "id":"t", "asset":"a", "start_frame":0, "end_frame":1,
            "channel_map":[[1]], "playback_rate":{"numerator":2,"denominator":1}
        }))
        .unwrap();
        // A frozen ownership hash must never silently discard a new playback clock.
        assert!(serde_json::to_value(View(&track)).is_err());
        track.playback_rate = None;
        assert!(serde_json::to_value(View(&track)).is_ok());
        // Transition envelopes likewise cannot be dropped from the frozen digest.
        track.transition = Some(rve_scene::AudioTransition {
            fade_in: Some(rve_scene::AudioSampleRange { start: 0, end: 1 }),
            fade_out: None,
        });
        assert!(serde_json::to_value(View(&track)).is_err());
    }
}
