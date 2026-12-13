//! Consuming admission conversion; no clone of a decoded source graph is needed.
use super::wire;

impl From<wire::Affine2> for rve_animation::Affine2 {
    fn from(source: wire::Affine2) -> Self {
        let wire::Affine2 { matrix } = source;
        Self { matrix }
    }
}

impl From<wire::Asset> for rve_scene::Asset {
    fn from(source: wire::Asset) -> Self {
        let wire::Asset { id, path, kind } = source;
        Self {
            id,
            path,
            kind: kind.into(),
        }
    }
}

impl From<wire::AssetKind> for rve_scene::AssetKind {
    fn from(source: wire::AssetKind) -> Self {
        match source {
            wire::AssetKind::Svg => Self::Svg,

            wire::AssetKind::Png => Self::Png,
        }
    }
}

impl From<wire::AudioAsset> for rve_scene::AudioAsset {
    fn from(source: wire::AudioAsset) -> Self {
        let wire::AudioAsset { id, path } = source;
        Self { id, path }
    }
}

impl From<wire::AudioTimeline> for rve_scene::AudioTimeline {
    fn from(source: wire::AudioTimeline) -> Self {
        let wire::AudioTimeline {
            sample_rate,
            channels,
            assets,
            tracks,
            word_cues,
        } = source;
        Self {
            sample_rate,
            channels,
            assets: assets.into_iter().map(Into::into).collect(),
            tracks: tracks.into_iter().map(Into::into).collect(),
            word_cues: word_cues.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::AudioTrack> for rve_scene::AudioTrack {
    fn from(source: wire::AudioTrack) -> Self {
        let wire::AudioTrack {
            id,
            asset,
            start_frame,
            end_frame,
            source_start_sample,
            source_end_sample,
            gain,
            fade_in_samples,
            fade_out_samples,
            looped,
            channel_map,
        } = source;
        Self {
            id,
            asset,
            start_frame,
            end_frame,
            source_start_sample,
            source_end_sample,
            playback_rate: None,
            transition: None,
            gain,
            fade_in_samples,
            fade_out_samples,
            looped,
            channel_map,
        }
    }
}

impl From<wire::AudioWordCue> for rve_scene::AudioWordCue {
    fn from(source: wire::AudioWordCue) -> Self {
        let wire::AudioWordCue {
            text,
            start_sample,
            end_sample,
        } = source;
        Self {
            text,
            start_sample,
            end_sample,
        }
    }
}

impl From<wire::BackdropGlass> for rve_scene::BackdropGlass {
    fn from(source: wire::BackdropGlass) -> Self {
        let wire::BackdropGlass {
            sigma,
            tint,
            refraction,
        } = source;
        Self {
            sigma,
            tint,
            refraction: refraction.map(Into::into),
        }
    }
}

impl From<wire::CanvasAxis> for super::super::CanvasAxis {
    fn from(source: wire::CanvasAxis) -> Self {
        match source {
            wire::CanvasAxis::Width => Self::Width,

            wire::CanvasAxis::Height => Self::Height,
        }
    }
}

impl From<wire::Capability> for super::super::Capability {
    fn from(source: wire::Capability) -> Self {
        match source {
            wire::Capability::Shapes => Self::Shapes,

            wire::Capability::Vectors => Self::Vectors,

            wire::Capability::Text => Self::Text,

            wire::Capability::ClusterMotion => Self::ClusterMotion,

            wire::Capability::Karaoke => Self::Karaoke,

            wire::Capability::NestedComposition => Self::NestedComposition,

            wire::Capability::Camera2d5 => Self::Camera2d5,

            wire::Capability::Rigs => Self::Rigs,

            wire::Capability::Particles => Self::Particles,

            wire::Capability::Materials => Self::Materials,

            wire::Capability::LiquidFields => Self::LiquidFields,

            wire::Capability::TemporalExposure => Self::TemporalExposure,

            wire::Capability::ColorTokens => Self::ColorTokens,

            wire::Capability::ContentSubstitution => Self::ContentSubstitution,

            wire::Capability::DataCharts => Self::DataCharts,

            wire::Capability::TransformTracks => Self::TransformTracks,

            wire::Capability::Images => Self::Images,

            wire::Capability::Svg => Self::Svg,

            wire::Capability::LineBoil => Self::LineBoil,

            wire::Capability::BrushPaint => Self::BrushPaint,

            wire::Capability::AlphaOutline => Self::AlphaOutline,

            wire::Capability::PixelSampling => Self::PixelSampling,

            wire::Capability::PaletteCycle => Self::PaletteCycle,

            wire::Capability::AudioEnvelopeDriver => Self::AudioEnvelopeDriver,

            wire::Capability::GlyphDistanceField => Self::GlyphDistanceField,

            wire::Capability::Native3d => Self::Native3d,

            wire::Capability::ProceduralTexture => Self::ProceduralTexture,
        }
    }
}

impl From<wire::ClusterAnchor> for rve_scene::ClusterAnchor {
    fn from(source: wire::ClusterAnchor) -> Self {
        match source {
            wire::ClusterAnchor::BaselineCenter => Self::BaselineCenter,

            wire::ClusterAnchor::InkCenter => Self::InkCenter,
        }
    }
}

impl From<wire::ClusterOrder> for rve_scene::ClusterOrder {
    fn from(source: wire::ClusterOrder) -> Self {
        match source {
            wire::ClusterOrder::Logical => Self::Logical,

            wire::ClusterOrder::VisualLeftToRight => Self::VisualLeftToRight,

            wire::ClusterOrder::VisualRightToLeft => Self::VisualRightToLeft,
        }
    }
}

impl From<wire::ColorExpr> for super::super::ColorExpr {
    fn from(source: wire::ColorExpr) -> Self {
        match source {
            wire::ColorExpr::Literal { value } => Self::Literal { value },

            wire::ColorExpr::Token { name } => Self::Token { name },
        }
    }
}

impl From<wire::Content> for rve_scene::Content {
    fn from(source: wire::Content) -> Self {
        match source {
            wire::Content::LiquidField { field } => Self::LiquidField {
                field: field.into(),
            },

            wire::Content::Composition { composition } => Self::Composition { composition },

            wire::Content::Vector { shape } => Self::Vector {
                shape: shape.into(),
            },

            wire::Content::Rect {
                width,
                height,
                radius,
            } => Self::Rect {
                width,
                height,
                radius,
            },

            wire::Content::Circle { radius } => Self::Circle { radius },

            wire::Content::Text {
                text,
                font,
                size,
                max_width,
            } => Self::Text {
                text,
                font,
                size,
                max_width,
            },

            wire::Content::Svg {
                asset,
                width,
                height,
            } => Self::Svg {
                asset,
                width,
                height,
            },

            wire::Content::Image {
                asset,
                width,
                height,
            } => Self::Image {
                asset,
                width,
                height,
            },

            wire::Content::Particles { emitter, radius } => Self::Particles {
                emitter: emitter.into(),
                radius,
            },
        }
    }
}

impl From<wire::DisplacementConfig> for rve_scene::DisplacementConfig {
    fn from(source: wire::DisplacementConfig) -> Self {
        let wire::DisplacementConfig {
            amplitude_px,
            cell_size_px,
            seed,
            hold_frames,
            clock,
            edge,
        } = source;
        Self {
            amplitude_px,
            cell_size_px,
            seed,
            hold_frames,
            clock: clock.into(),
            edge: edge.into(),
        }
    }
}

impl From<wire::Easing> for rve_animation::Easing {
    fn from(source: wire::Easing) -> Self {
        match source {
            wire::Easing::Linear => Self::Linear,

            wire::Easing::Step => Self::Step,

            wire::Easing::CubicBezier { x1, y1, x2, y2 } => Self::CubicBezier { x1, y1, x2, y2 },

            wire::Easing::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            } => Self::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            },

            wire::Easing::Elastic => Self::Elastic,

            wire::Easing::Bounce => Self::Bounce,
        }
    }
}

impl From<wire::Effect> for rve_scene::Effect {
    fn from(source: wire::Effect) -> Self {
        match source {
            wire::Effect::Blur { sigma } => Self::Blur { sigma },

            wire::Effect::Glow {
                sigma,
                color,
                intensity,
            } => Self::Glow {
                sigma,
                color,
                intensity,
            },

            wire::Effect::DropShadow {
                offset,
                sigma,
                color,
            } => Self::DropShadow {
                offset,
                sigma,
                color,
            },

            wire::Effect::Bloom {
                threshold,
                knee,
                sigma,
                intensity,
            } => Self::Bloom {
                threshold,
                knee,
                sigma,
                intensity,
            },

            wire::Effect::Grain {
                amount,
                seed,
                hold_frames,
                clock,
                chromatic,
            } => Self::Grain {
                amount,
                seed,
                hold_frames,
                clock: clock.into(),
                chromatic,
            },

            wire::Effect::Displacement {
                amplitude_px,
                cell_size_px,
                seed,
                hold_frames,
                clock,
                edge,
            } => Self::Displacement {
                amplitude_px,
                cell_size_px,
                seed,
                hold_frames,
                clock: clock.into(),
                edge: edge.into(),
            },

            wire::Effect::Kernel {
                kernel,
                parameters,
                seed,
                hold_frames,
                clock,
            } => Self::Kernel {
                kernel,
                parameters,
                seed,
                hold_frames,
                clock: clock.into(),
            },
        }
    }
}

impl From<wire::EffectClock> for rve_scene::EffectClock {
    fn from(source: wire::EffectClock) -> Self {
        match source {
            wire::EffectClock::Owner => Self::Owner,

            wire::EffectClock::Layer => Self::Layer,
        }
    }
}

impl From<wire::FillRule> for rve_scene::vector::FillRule {
    fn from(source: wire::FillRule) -> Self {
        match source {
            wire::FillRule::NonZero => Self::NonZero,

            wire::FillRule::EvenOdd => Self::EvenOdd,
        }
    }
}

impl From<wire::FontAsset> for rve_scene::FontAsset {
    fn from(source: wire::FontAsset) -> Self {
        let wire::FontAsset { id, path, family } = source;
        Self { id, path, family }
    }
}

impl From<wire::FrameExpr> for super::super::FrameExpr {
    fn from(source: wire::FrameExpr) -> Self {
        match source {
            wire::FrameExpr::Frame { frame } => Self::Frame { frame },

            wire::FrameExpr::Event { name, offset } => Self::Event { name, offset },

            wire::FrameExpr::EndBefore { frames } => Self::EndBefore { frames },
        }
    }
}

impl From<wire::FrameRate> for rve_scene::FrameRate {
    fn from(source: wire::FrameRate) -> Self {
        let wire::FrameRate {
            numerator,
            denominator,
        } = source;
        Self {
            numerator,
            denominator,
        }
    }
}

impl From<wire::Gradient> for rve_scene::Gradient {
    fn from(source: wire::Gradient) -> Self {
        match source {
            wire::Gradient::Linear { start, end, stops } => Self::Linear {
                start,
                end,
                stops: stops.into_iter().map(Into::into).collect(),
            },

            wire::Gradient::Radial {
                center,
                radius,
                stops,
            } => Self::Radial {
                center,
                radius,
                stops: stops.into_iter().map(Into::into).collect(),
            },
        }
    }
}

impl From<wire::GradientStop> for rve_scene::GradientStop {
    fn from(source: wire::GradientStop) -> Self {
        let wire::GradientStop { offset, color } = source;
        Self { offset, color }
    }
}

impl From<wire::Karaoke> for rve_scene::Karaoke {
    fn from(source: wire::Karaoke) -> Self {
        let wire::Karaoke {
            clock,
            bindings,
            mode,
            before_color,
            active_color,
            after_color,
        } = source;
        Self {
            clock: clock.into(),
            bindings: bindings.into_iter().map(Into::into).collect(),
            mode: mode.into(),
            before_color,
            active_color,
            after_color,
        }
    }
}

impl From<wire::KaraokeClock> for rve_scene::KaraokeClock {
    fn from(source: wire::KaraokeClock) -> Self {
        match source {
            wire::KaraokeClock::RootAudioWordCues {} => Self::RootAudioWordCues {},
        }
    }
}

impl From<wire::KaraokeMode> for rve_scene::KaraokeMode {
    fn from(source: wire::KaraokeMode) -> Self {
        match source {
            wire::KaraokeMode::Step => Self::Step,

            wire::KaraokeMode::ClusterSweep => Self::ClusterSweep,
        }
    }
}

impl From<wire::Keyframe> for rve_animation::Keyframe {
    fn from(source: wire::Keyframe) -> Self {
        let wire::Keyframe {
            frame,
            value,
            easing,
        } = source;
        Self {
            frame,
            value,
            easing: easing.into(),
        }
    }
}

impl From<wire::LayerDepth> for rve_scene::LayerDepth {
    fn from(source: wire::LayerDepth) -> Self {
        let wire::LayerDepth { z, keyframes } = source;
        Self {
            z,
            screen_space: false,
            keyframes: keyframes.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::LineCap> for rve_scene::vector::LineCap {
    fn from(source: wire::LineCap) -> Self {
        match source {
            wire::LineCap::Butt => Self::Butt,

            wire::LineCap::Round => Self::Round,

            wire::LineCap::Square => Self::Square,
        }
    }
}

impl From<wire::LineJoin> for rve_scene::vector::LineJoin {
    fn from(source: wire::LineJoin) -> Self {
        match source {
            wire::LineJoin::Miter => Self::Miter,

            wire::LineJoin::Round => Self::Round,

            wire::LineJoin::Bevel => Self::Bevel,
        }
    }
}

impl From<wire::LiquidBlob> for rve_scene::LiquidBlob {
    fn from(source: wire::LiquidBlob) -> Self {
        let wire::LiquidBlob {
            center,
            radius,
            animations,
        } = source;
        Self {
            center,
            radius,
            animations: animations.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::LiquidField> for rve_scene::LiquidField {
    fn from(source: wire::LiquidField) -> Self {
        let wire::LiquidField {
            blobs,
            smoothness,
            soft_edge,
        } = source;
        Self {
            blobs: blobs.into_iter().map(Into::into).collect(),
            smoothness,
            soft_edge,
        }
    }
}

impl From<wire::LiquidProperty> for rve_scene::LiquidProperty {
    fn from(source: wire::LiquidProperty) -> Self {
        match source {
            wire::LiquidProperty::X => Self::X,

            wire::LiquidProperty::Y => Self::Y,

            wire::LiquidProperty::Radius => Self::Radius,
        }
    }
}

impl From<wire::LiquidTrack> for rve_scene::LiquidTrack {
    fn from(source: wire::LiquidTrack) -> Self {
        let wire::LiquidTrack {
            property,
            keyframes,
        } = source;
        Self {
            property: property.into(),
            keyframes: keyframes.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::Mask> for rve_scene::Mask {
    fn from(source: wire::Mask) -> Self {
        let wire::Mask {
            content,
            transform,
            animations,
            invert,
        } = source;
        Self {
            content: content.into(),
            transform: transform.into(),
            animations: animations.into_iter().map(Into::into).collect(),
            invert,
        }
    }
}

impl From<wire::MotionPath> for rve_animation::MotionPath {
    fn from(source: wire::MotionPath) -> Self {
        let wire::MotionPath {
            segments,
            transform,
        } = source;
        Self {
            segments: segments.into_iter().map(Into::into).collect(),
            transform: transform.into(),
        }
    }
}

impl From<wire::MotionPathAnimation> for rve_scene::MotionPathAnimation {
    fn from(source: wire::MotionPathAnimation) -> Self {
        let wire::MotionPathAnimation {
            path,
            start_frame,
            end_frame,
            easing,
            orient_to_path,
        } = source;
        Self {
            path: path.into(),
            start_frame,
            end_frame,
            easing: easing.into(),
            orient_to_path,
        }
    }
}

impl From<wire::NumberExpr> for super::super::NumberExpr {
    fn from(source: wire::NumberExpr) -> Self {
        match source {
            wire::NumberExpr::Literal { value } => Self::Literal { value },

            wire::NumberExpr::Parameter { name } => Self::Parameter { name },

            wire::NumberExpr::Canvas { axis, fraction } => Self::Canvas {
                axis: axis.into(),
                fraction,
            },

            wire::NumberExpr::Ordinal {} => Self::Ordinal {},

            wire::NumberExpr::ItemNumber { field } => Self::ItemNumber { field },

            wire::NumberExpr::Add { left, right } => Self::Add {
                left: Box::new((*left).into()),
                right: Box::new((*right).into()),
            },

            wire::NumberExpr::Multiply { left, right } => Self::Multiply {
                left: Box::new((*left).into()),
                right: Box::new((*right).into()),
            },

            wire::NumberExpr::Min { left, right } => Self::Min {
                left: Box::new((*left).into()),
                right: Box::new((*right).into()),
            },

            wire::NumberExpr::Max { left, right } => Self::Max {
                left: Box::new((*left).into()),
                right: Box::new((*right).into()),
            },

            wire::NumberExpr::Clamp {
                value,
                minimum,
                maximum,
            } => Self::Clamp {
                value: Box::new((*value).into()),
                minimum: Box::new((*minimum).into()),
                maximum: Box::new((*maximum).into()),
            },

            wire::NumberExpr::Map {
                value,
                input,
                output,
                clamp,
            } => Self::Map {
                value: Box::new((*value).into()),
                input,
                output,
                clamp,
            },
        }
    }
}

impl From<wire::NumberParameter> for super::super::NumberParameter {
    fn from(source: wire::NumberParameter) -> Self {
        let wire::NumberParameter {
            default,
            minimum,
            maximum,
        } = source;
        Self {
            default,
            minimum,
            maximum,
        }
    }
}

impl From<wire::OutputDither> for rve_scene::OutputDither {
    fn from(source: wire::OutputDither) -> Self {
        match source {
            wire::OutputDither::OrderedBayer8 {} => Self::OrderedBayer8 {},
        }
    }
}

impl From<wire::OutputSettings> for rve_scene::OutputSettings {
    fn from(source: wire::OutputSettings) -> Self {
        let wire::OutputSettings { dither, temporal } = source;
        Self {
            dither: dither.map(Into::into),
            temporal: temporal.map(Into::into),
            // Frozen output syntax cannot request a later owner-final pixel contract.
            pixel_canvas: None,
        }
    }
}

impl From<wire::ParticleEmitter> for rve_animation::ParticleEmitter {
    fn from(source: wire::ParticleEmitter) -> Self {
        let wire::ParticleEmitter {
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
        } = source;
        Self {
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
        }
    }
}

impl From<wire::PathCommand> for rve_scene::vector::PathCommand {
    fn from(source: wire::PathCommand) -> Self {
        match source {
            wire::PathCommand::Move { to } => Self::Move { to },

            wire::PathCommand::Line { to } => Self::Line { to },

            wire::PathCommand::Cubic {
                control1,
                control2,
                to,
            } => Self::Cubic {
                control1,
                control2,
                to,
            },

            wire::PathCommand::Close {} => Self::Close {},
        }
    }
}

impl From<wire::PathSegment> for rve_animation::PathSegment {
    fn from(source: wire::PathSegment) -> Self {
        match source {
            wire::PathSegment::Line { start, end } => Self::Line { start, end },

            wire::PathSegment::CubicBezier {
                start,
                control1,
                control2,
                end,
            } => Self::CubicBezier {
                start,
                control1,
                control2,
                end,
            },
        }
    }
}

impl From<wire::Property> for rve_animation::Property {
    fn from(source: wire::Property) -> Self {
        match source {
            wire::Property::X => Self::X,

            wire::Property::Y => Self::Y,

            wire::Property::ScaleX => Self::ScaleX,

            wire::Property::ScaleY => Self::ScaleY,

            wire::Property::RotationDegrees => Self::RotationDegrees,

            wire::Property::Opacity => Self::Opacity,
        }
    }
}

impl From<wire::RecipeCanvas> for super::super::RecipeCanvas {
    fn from(source: wire::RecipeCanvas) -> Self {
        let wire::RecipeCanvas { width, height, fps } = source;
        Self {
            width,
            height,
            fps: fps.into(),
        }
    }
}

impl From<wire::RecipeContent> for super::super::RecipeContent {
    fn from(source: wire::RecipeContent) -> Self {
        match source {
            wire::RecipeContent::Rect {
                width,
                height,
                radius,
            } => Self::Rect {
                width: width.into(),
                height: height.into(),
                radius: radius.into(),
            },

            wire::RecipeContent::Circle { radius } => Self::Circle {
                radius: radius.into(),
            },

            wire::RecipeContent::Text {
                text,
                font,
                size,
                max_width,
            } => Self::Text {
                text: text.into(),
                font,
                size: size.into(),
                max_width: max_width.into(),
            },

            wire::RecipeContent::Image {
                asset,
                width,
                height,
            } => Self::Image {
                asset,
                width: width.into(),
                height: height.into(),
            },

            wire::RecipeContent::Svg {
                asset,
                width,
                height,
            } => Self::Svg {
                asset,
                width: width.into(),
                height: height.into(),
            },

            wire::RecipeContent::Vector { shape } => Self::Vector {
                shape: shape.into(),
            },

            wire::RecipeContent::LiquidField { field } => Self::LiquidField {
                field: field.into(),
            },

            wire::RecipeContent::Particles { emitter, radius } => Self::Particles {
                emitter: emitter.into(),
                radius: radius.into(),
            },
        }
    }
}

impl From<wire::RecipeContentInputs> for super::super::RecipeContentInputs {
    fn from(source: wire::RecipeContentInputs) -> Self {
        let wire::RecipeContentInputs { text, items } = source;
        Self {
            text,
            items: items
                .into_iter()
                .map(|(key, value)| (key, value.into_iter().map(Into::into).collect()))
                .collect(),
        }
    }
}

impl From<wire::RecipeDefinition> for super::super::RecipeDefinition {
    fn from(source: wire::RecipeDefinition) -> Self {
        let wire::RecipeDefinition {
            authoring_version,
            id,
            revision,
            name,
            description,
            parameters,
            required_capabilities,
            background,
            nodes,
        } = source;
        Self {
            authoring_version,
            id,
            revision,
            name,
            description,
            parameters: parameters
                .into_iter()
                .map(|(key, value)| (key, value.into()))
                .collect(),
            required_capabilities: required_capabilities.into_iter().map(Into::into).collect(),
            background: background.into(),
            nodes: nodes.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::RecipeItem> for super::super::RecipeItem {
    fn from(source: wire::RecipeItem) -> Self {
        let wire::RecipeItem { id, text, numbers } = source;
        Self { id, text, numbers }
    }
}

impl From<wire::RecipeKeyframe> for super::super::RecipeKeyframe {
    fn from(source: wire::RecipeKeyframe) -> Self {
        let wire::RecipeKeyframe { at, value, easing } = source;
        Self {
            at: at.into(),
            value: value.into(),
            easing: easing.into(),
        }
    }
}

impl From<wire::RecipeLayer> for super::super::RecipeLayer {
    fn from(source: wire::RecipeLayer) -> Self {
        let wire::RecipeLayer {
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
        } = source;
        Self {
            role,
            content: content.into(),
            color: color.into(),
            transform: transform.into(),
            window: window.into(),
            animations: animations.into_iter().map(Into::into).collect(),
            gradient: gradient.map(Into::into),
            mask: mask.map(Into::into),
            effects: effects.into_iter().map(Into::into).collect(),
            motion_path: motion_path.map(Into::into),
            depth: depth.map(Into::into),
            text_motion: text_motion.map(Into::into),
            karaoke: karaoke.map(Into::into),
            backdrop: backdrop.map(Into::into),
        }
    }
}

impl From<wire::RecipeNode> for super::super::RecipeNode {
    fn from(source: wire::RecipeNode) -> Self {
        match source {
            wire::RecipeNode::Layer { layer } => Self::Layer {
                layer: Box::new((*layer).into()),
            },

            wire::RecipeNode::Group {
                role,
                transform,
                window,
                animations,
                nodes,
            } => Self::Group {
                role,
                transform: transform.into(),
                window: window.into(),
                animations: animations.into_iter().map(Into::into).collect(),
                nodes: nodes.into_iter().map(Into::into).collect(),
            },

            wire::RecipeNode::ForEach { role, items, nodes } => Self::ForEach {
                role,
                items,
                nodes: nodes.into_iter().map(Into::into).collect(),
            },

            wire::RecipeNode::BarChart {
                role,
                items,
                value_field,
                bounds,
                domain,
                color,
                gap,
            } => Self::BarChart {
                role,
                items,
                value_field,
                bounds: bounds.into(),
                domain,
                color: color.into(),
                gap: gap.into(),
            },
        }
    }
}

impl From<wire::RecipeRect> for super::super::RecipeRect {
    fn from(source: wire::RecipeRect) -> Self {
        let wire::RecipeRect {
            x,
            y,
            width,
            height,
        } = source;
        Self {
            x: x.into(),
            y: y.into(),
            width: width.into(),
            height: height.into(),
        }
    }
}

impl From<wire::RecipeRef> for super::super::RecipeRef {
    fn from(source: wire::RecipeRef) -> Self {
        let wire::RecipeRef { id, revision } = source;
        Self { id, revision }
    }
}

impl From<wire::RecipeRequest> for super::super::RecipeRequest {
    fn from(source: wire::RecipeRequest) -> Self {
        let wire::RecipeRequest {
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
        } = source;
        Self {
            authoring_version,
            recipe: recipe.into(),
            instance_id,
            name,
            canvas: canvas.into(),
            timeline: timeline.into(),
            content: content.into(),
            theme,
            parameters,
            seed,
            fonts: fonts.into_iter().map(Into::into).collect(),
            assets: assets.into_iter().map(Into::into).collect(),
            audio: audio.map(Into::into),
            output: output.map(Into::into),
        }
    }
}

impl From<wire::RecipeTimeline> for super::super::RecipeTimeline {
    fn from(source: wire::RecipeTimeline) -> Self {
        let wire::RecipeTimeline {
            duration_frames,
            events,
        } = source;
        Self {
            duration_frames,
            events,
        }
    }
}

impl From<wire::RecipeTrack> for super::super::RecipeTrack {
    fn from(source: wire::RecipeTrack) -> Self {
        let wire::RecipeTrack {
            property,
            keyframes,
        } = source;
        Self {
            property: property.into(),
            keyframes: keyframes.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::RecipeTransform> for super::super::RecipeTransform {
    fn from(source: wire::RecipeTransform) -> Self {
        let wire::RecipeTransform {
            x,
            y,
            rotation,
            scale_x,
            scale_y,
            opacity,
        } = source;
        Self {
            x: x.into(),
            y: y.into(),
            rotation: rotation.into(),
            scale_x: scale_x.into(),
            scale_y: scale_y.into(),
            opacity: opacity.into(),
        }
    }
}

impl From<wire::RecipeWindow> for super::super::RecipeWindow {
    fn from(source: wire::RecipeWindow) -> Self {
        let wire::RecipeWindow { start, end } = source;
        Self {
            start: start.into(),
            end: end.map(Into::into),
        }
    }
}

impl From<wire::RevealRange> for rve_scene::vector::RevealRange {
    fn from(source: wire::RevealRange) -> Self {
        let wire::RevealRange { start, end } = source;
        Self { start, end }
    }
}

impl From<wire::SampleEdge> for rve_scene::SampleEdge {
    fn from(source: wire::SampleEdge) -> Self {
        match source {
            wire::SampleEdge::Transparent => Self::Transparent,

            wire::SampleEdge::Clamp => Self::Clamp,
        }
    }
}

impl From<wire::ShutterFraction> for rve_scene::ShutterFraction {
    fn from(source: wire::ShutterFraction) -> Self {
        let wire::ShutterFraction {
            numerator,
            denominator,
        } = source;
        Self {
            numerator,
            denominator,
        }
    }
}

impl From<wire::StrokeStyle> for rve_scene::vector::StrokeStyle {
    fn from(source: wire::StrokeStyle) -> Self {
        let wire::StrokeStyle {
            width,
            line_cap,
            line_join,
            miter_limit,
            dash_array,
            dash_offset,
        } = source;
        Self {
            width,
            line_cap: line_cap.into(),
            line_join: line_join.into(),
            miter_limit,
            dash_array,
            dash_offset,
        }
    }
}

impl From<wire::TemporalBoundary> for rve_scene::TemporalBoundary {
    fn from(source: wire::TemporalBoundary) -> Self {
        match source {
            wire::TemporalBoundary::Clamp => Self::Clamp,
        }
    }
}

impl From<wire::TemporalOutput> for rve_scene::TemporalOutput {
    fn from(source: wire::TemporalOutput) -> Self {
        match source {
            wire::TemporalOutput::MotionBlur {
                samples,
                shutter,
                boundary,
            } => Self::MotionBlur {
                samples,
                shutter: shutter.into(),
                boundary: boundary.into(),
            },
        }
    }
}

impl From<wire::TextExpr> for super::super::TextExpr {
    fn from(source: wire::TextExpr) -> Self {
        match source {
            wire::TextExpr::Literal { value } => Self::Literal { value },

            wire::TextExpr::Slot { name } => Self::Slot { name },

            wire::TextExpr::ItemText { field } => Self::ItemText { field },
        }
    }
}

impl From<wire::TextMotion> for rve_scene::TextMotion {
    fn from(source: wire::TextMotion) -> Self {
        let wire::TextMotion {
            unit,
            order,
            anchor,
            start_frame,
            stagger_frames,
            tracks,
        } = source;
        Self {
            unit: unit.into(),
            order: order.into(),
            anchor: anchor.into(),
            start_frame,
            stagger_frames,
            tracks: tracks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::TextMotionUnit> for rve_scene::TextMotionUnit {
    fn from(source: wire::TextMotionUnit) -> Self {
        match source {
            wire::TextMotionUnit::ShapedCluster => Self::ShapedCluster,
        }
    }
}

impl From<wire::Track> for rve_animation::Track {
    fn from(source: wire::Track) -> Self {
        let wire::Track {
            property,
            keyframes,
        } = source;
        Self {
            property: property.into(),
            keyframes: keyframes.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::Transform> for rve_scene::Transform {
    fn from(source: wire::Transform) -> Self {
        let wire::Transform {
            x,
            y,
            scale_x,
            scale_y,
            rotation_degrees,
            opacity,
        } = source;
        Self {
            x,
            y,
            scale_x,
            scale_y,
            rotation_degrees,
            opacity,
            // The frozen Authoring1 wire format predates transform anchors.
            anchor: None,
        }
    }
}

impl From<wire::VectorMorph> for rve_scene::VectorMorph {
    fn from(source: wire::VectorMorph) -> Self {
        let wire::VectorMorph { target, keyframes } = source;
        Self {
            target: target.into(),
            keyframes: keyframes.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::VectorMorphKeyframe> for rve_scene::VectorMorphKeyframe {
    fn from(source: wire::VectorMorphKeyframe) -> Self {
        let wire::VectorMorphKeyframe {
            frame,
            progress,
            easing,
        } = source;
        Self {
            frame,
            progress,
            easing: easing.into(),
        }
    }
}

impl From<wire::VectorPath> for rve_scene::vector::VectorPath {
    fn from(source: wire::VectorPath) -> Self {
        let wire::VectorPath {
            commands,
            fill_rule,
        } = source;
        Self {
            commands: commands.into_iter().map(Into::into).collect(),
            fill_rule: fill_rule.into(),
        }
    }
}

impl From<wire::VectorReveal> for rve_scene::VectorReveal {
    fn from(source: wire::VectorReveal) -> Self {
        let wire::VectorReveal { keyframes } = source;
        Self {
            keyframes: keyframes.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wire::VectorRevealKeyframe> for rve_scene::VectorRevealKeyframe {
    fn from(source: wire::VectorRevealKeyframe) -> Self {
        let wire::VectorRevealKeyframe {
            frame,
            range,
            easing,
        } = source;
        Self {
            frame,
            range: range.into(),
            easing: easing.into(),
        }
    }
}

impl From<wire::VectorShape> for rve_scene::VectorShape {
    fn from(source: wire::VectorShape) -> Self {
        let wire::VectorShape {
            source,
            fill,
            stroke,
            reveal,
            morph,
        } = source;
        Self {
            source: source.into(),
            fill,
            stroke: stroke.map(Into::into),
            reveal: reveal.map(Into::into),
            morph: morph.map(Into::into),
        }
    }
}

impl From<wire::VectorSource> for rve_scene::VectorSource {
    fn from(source: wire::VectorSource) -> Self {
        match source {
            wire::VectorSource::Inline { path } => Self::Inline { path: path.into() },

            wire::VectorSource::SvgPath { asset, path_id } => Self::SvgPath { asset, path_id },
        }
    }
}

impl From<wire::WordBinding> for rve_scene::WordBinding {
    fn from(source: wire::WordBinding) -> Self {
        let wire::WordBinding {
            cue_index,
            byte_start,
            byte_end,
        } = source;
        Self {
            cue_index,
            byte_start,
            byte_end,
        }
    }
}
