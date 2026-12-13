//! Pure-Rust code-first composition SDK for the Rust Video Engine.
//!
//! This is the Rust-native counterpart of the code-as-video authoring models
//! used by Remotion, Motion Canvas, Manim, Revideo and HyperFrames: a scene is
//! ordinary Rust code, frame time is explicit, and the output is a validated
//! current scene document rendered by the existing native engine. No HTML, CSS,
//! JavaScript, browser or Node runtime is involved.
//!
//! Typed native content and procedural stages share the same scene validation path.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

pub mod anatomy;
pub mod cues;
pub mod design;
pub mod dynamics;
pub mod fluid;
pub mod interpolate;
pub mod interpolate_strings;
pub mod library;
pub mod routing;
pub mod schedule;
pub mod spring;
pub mod storyboard;
pub mod studio;
pub mod surfaces;
pub mod timecode;
pub mod world;
pub use rve_animation::ParticleEmitter;
pub use rve_animation::{TwoBoneIkSolution, solve_two_bone_ik};
pub use rve_scene as scene;
pub mod prelude {
    pub use super::cues::{Cue, CuePlacement, CuePosition, CueSheet, ResolvedCueMotion};
    pub use super::interpolate::{
        Curve, Extrapolate, InterpolationOptions, OutputMapping, interpolate,
    };
    pub use super::interpolate_strings::{StringInterpolationKind, interpolate_string};
    pub use super::schedule::{Motion, MotionProperty, MotionSchedule};
    pub use super::spring::{SpringConfig, SpringSample, spring_at_frame};
    pub use super::studio::{Finish, Shot, Stage};
    pub use super::{
        Actor, ActorStyle, Animation, Arm, AudioEnvelope, Color, Easing, Effect, Film, Font,
        Keyframe, Layer, Leg, Transition,
    };
}

/// Linear-light-ish RGBA color in the 0..=1 range understood by the scene format.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f64; 4]);

impl Color {
    pub const fn rgb(r: f64, g: f64, b: f64) -> Self {
        Self([r, g, b, 1.0])
    }
    pub const fn rgba(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self([r, g, b, a])
    }
    /// Parse `#rrggbb` or `#rrggbbaa`.
    pub fn hex(value: &str) -> Self {
        let hex = value.strip_prefix('#').unwrap_or(value);
        assert!(
            hex.len() == 6 || hex.len() == 8,
            "color must be #rrggbb or #rrggbbaa"
        );
        let channel = |index: usize| -> f64 {
            u8::from_str_radix(&hex[index..index + 2], 16).expect("valid hex color") as f64 / 255.0
        };
        Self([
            channel(0),
            channel(2),
            channel(4),
            if hex.len() == 8 { channel(6) } else { 1.0 },
        ])
    }
    fn json(self) -> Value {
        json!(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    Linear,
    EaseInOut,
    EaseIn,
    EaseOut,
    Step,
}

impl Easing {
    fn json(self) -> Value {
        match self {
            Self::Linear => json!({"type": "linear"}),
            Self::EaseInOut => {
                json!({"type": "cubic_bezier", "x1": 0.42, "y1": 0.0, "x2": 0.58, "y2": 1.0})
            }
            Self::EaseOut => {
                json!({"type": "cubic_bezier", "x1": 0.16, "y1": 1.0, "x2": 0.3, "y2": 1.0})
            }
            Self::EaseIn => {
                // Reverse the ease-out curve around (0.5, 0.5) for time-symmetric returns.
                json!({"type": "cubic_bezier", "x1": 0.7, "y1": 0.0, "x2": 0.84, "y2": 0.0})
            }
            Self::Step => json!({"type": "step"}),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Keyframe {
    pub frame: u32,
    pub value: f64,
    pub easing: Easing,
}

impl Keyframe {
    pub const fn new(frame: u32, value: f64) -> Self {
        Self {
            frame,
            value,
            easing: Easing::EaseInOut,
        }
    }
    pub const fn linear(frame: u32, value: f64) -> Self {
        Self {
            frame,
            value,
            easing: Easing::Linear,
        }
    }
    pub const fn with_easing(frame: u32, value: f64, easing: Easing) -> Self {
        Self {
            frame,
            value,
            easing,
        }
    }
}

/// One scalar animation track. Property names match the scene format's transform
/// properties, e.g. `x`, `y`, `opacity`, `rotation_degrees`, `scale_x`.
#[derive(Clone, Debug)]
pub struct Animation {
    pub property: String,
    pub keyframes: Vec<Keyframe>,
}

impl Animation {
    /// Fully readable local frames (inclusive), with optional fades on each side.
    pub fn reading_hold(
        first: u32,
        last: u32,
        fade_in: u32,
        fade_out: u32,
    ) -> Result<Self, String> {
        if first > last || fade_in > first {
            return Err("reading hold needs ordered frames and room for the incoming fade".into());
        }
        let end = last.checked_add(fade_out).ok_or("reading hold overflow")?;
        let mut keys = Vec::with_capacity(4);
        // Omit duplicate boundary keys for a one-frame hold or a cut.
        if fade_in > 0 {
            keys.push(Keyframe::new(first - fade_in, 0.));
        }
        keys.push(Keyframe::new(first, 1.));
        if last > first {
            keys.push(Keyframe::new(last, 1.));
        }
        if fade_out > 0 {
            keys.push(Keyframe::new(end, 0.));
        }
        Ok(Self::new("opacity", keys))
    }

    pub fn new(property: impl Into<String>, mut keyframes: Vec<Keyframe>) -> Self {
        keyframes.sort_by_key(|key| key.frame);
        Self {
            property: property.into(),
            keyframes,
        }
    }
    pub fn linear(property: impl Into<String>, keys: impl IntoIterator<Item = (u32, f64)>) -> Self {
        Self::new(
            property,
            keys.into_iter()
                .map(|(frame, value)| Keyframe::linear(frame, value))
                .collect(),
        )
    }
}

#[derive(Clone, Debug)]
enum Content {
    Native(std::sync::Arc<rve_scene::Content>),
    Rect {
        width: f64,
        height: f64,
        radius: f64,
    },
    Circle {
        radius: f64,
    },
    Composition {
        id: String,
    },
    Text {
        text: String,
        font: String,
        size: f64,
        max_width: f64,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct GradientStop {
    pub offset: f64,
    pub color: Color,
}

#[derive(Clone, Debug)]
pub enum Gradient {
    Linear {
        start: [f64; 2],
        end: [f64; 2],
        stops: Vec<GradientStop>,
    },
    Radial {
        center: [f64; 2],
        radius: f64,
        stops: Vec<GradientStop>,
    },
}

impl Gradient {
    pub fn linear(start: [f64; 2], end: [f64; 2], stops: Vec<GradientStop>) -> Self {
        Self::Linear { start, end, stops }
    }
    pub fn radial(center: [f64; 2], radius: f64, stops: Vec<GradientStop>) -> Self {
        Self::Radial {
            center,
            radius,
            stops,
        }
    }
    fn to_json(&self) -> Result<Value, String> {
        let (kind, values, stops) = match self {
            Self::Linear { start, end, stops } => {
                if start == end {
                    return Err("linear gradient endpoints must differ".into());
                }
                ("linear", json!({"start": start, "end": end}), stops)
            }
            Self::Radial {
                center,
                radius,
                stops,
            } => {
                if *radius <= 0.0 {
                    return Err("radial gradient radius must be positive".into());
                }
                ("radial", json!({"center": center, "radius": radius}), stops)
            }
        };
        if !(2..=16).contains(&stops.len()) {
            return Err("gradient needs 2..=16 stops".into());
        }
        let mut previous = -1.0;
        let mut json_stops = Vec::with_capacity(stops.len());
        for stop in stops {
            if !(0.0..=1.0).contains(&stop.offset) || stop.offset <= previous {
                return Err("gradient stops must be strictly increasing in 0..=1".into());
            }
            previous = stop.offset;
            json_stops.push(json!({"offset": stop.offset, "color": stop.color.0}));
        }
        let mut object = values;
        object["type"] = json!(kind);
        object["stops"] = Value::Array(json_stops);
        Ok(object)
    }
}

/// Native source effect parameters. These map directly to scene effects and
/// are evaluated by the existing CPU/Metal compositor.
#[derive(Clone, Debug)]
pub enum Effect {
    DropShadow {
        offset: [f64; 2],
        sigma: f64,
        color: Color,
    },
    Bloom {
        threshold: f64,
        knee: f64,
        sigma: f64,
        intensity: f64,
    },
    Grain {
        amount: f64,
        seed: u32,
        hold_frames: u32,
        chromatic: bool,
    },
}

impl Effect {
    pub fn drop_shadow(offset: [f64; 2], sigma: f64, color: Color) -> Self {
        Self::DropShadow {
            offset,
            sigma,
            color,
        }
    }
    pub fn bloom(threshold: f64, knee: f64, sigma: f64, intensity: f64) -> Self {
        Self::Bloom {
            threshold,
            knee,
            sigma,
            intensity,
        }
    }
    pub fn grain(amount: f64, seed: u32, hold_frames: u32, chromatic: bool) -> Self {
        Self::Grain {
            amount,
            seed,
            hold_frames,
            chromatic,
        }
    }
    fn to_json(&self) -> Result<Value, String> {
        match self {
            Self::DropShadow {
                offset,
                sigma,
                color,
            } => {
                if !sigma.is_finite() || *sigma < 0.0 {
                    return Err("drop_shadow sigma must be finite and non-negative".into());
                }
                Ok(
                    json!({"type": "drop_shadow", "offset": offset, "sigma": sigma, "color": color.0}),
                )
            }
            Self::Bloom {
                threshold,
                knee,
                sigma,
                intensity,
            } => {
                if *sigma < 0.0 || *threshold < 0.0 || *knee < 0.0 || *intensity < 0.0 {
                    return Err("bloom parameters must be non-negative".into());
                }
                Ok(
                    json!({"type": "bloom", "threshold": threshold, "knee": knee, "sigma": sigma, "intensity": intensity}),
                )
            }
            Self::Grain {
                amount,
                seed,
                hold_frames,
                chromatic,
            } => {
                if !(0.0..=1.0).contains(amount) {
                    return Err("grain amount must be in 0..=1".into());
                }
                Ok(
                    json!({"type": "grain", "amount": amount, "seed": seed, "hold_frames": hold_frames, "clock": "owner", "chromatic": chromatic}),
                )
            }
        }
    }
}

/// Normalized per-frame RMS envelope loaded from a local PCM16 WAV. This is a
/// bounded authoring helper, not an audio analysis engine: its values drive
/// ordinary compose keyframes.
#[derive(Clone, Debug)]
pub struct AudioEnvelope {
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub duration_frames: u32,
    pub rms: Vec<f64>,
}

impl AudioEnvelope {
    pub fn from_wav(
        path: impl AsRef<Path>,
        fps_numerator: u32,
        fps_denominator: u32,
        duration_frames: u32,
    ) -> Result<Self, String> {
        if fps_numerator == 0 || fps_denominator == 0 || duration_frames == 0 {
            return Err("audio envelope needs positive fps and duration".into());
        }
        if duration_frames > 1_000_000 {
            return Err("audio envelope duration is too large".into());
        }
        let mut reader = hound::WavReader::open(path.as_ref())
            .map_err(|error| format!("cannot open WAV: {error}"))?;
        let spec = reader.spec();
        if spec.channels == 0 || spec.sample_rate == 0 {
            return Err("WAV has no channels or sample rate".into());
        }
        let channels = usize::from(spec.channels);
        let samples_per_frame =
            f64::from(spec.sample_rate) * f64::from(fps_denominator) / f64::from(fps_numerator);
        if samples_per_frame <= 0.0 {
            return Err("invalid samples-per-frame".into());
        }
        let mut mono = Vec::new();
        for sample in reader.samples::<i16>() {
            mono.push(
                f64::from(sample.map_err(|error| format!("invalid WAV sample: {error}"))?)
                    / 32768.0,
            );
        }
        if mono.len() % channels != 0 {
            return Err("WAV sample count is not interleaved by channel".into());
        }
        let mut rms = vec![0.0; duration_frames as usize];
        let mono_frames = mono.len() / channels;
        let mut cursor = 0_usize;
        for (frame, value) in rms.iter_mut().enumerate() {
            let start = ((frame as f64) * samples_per_frame).floor() as usize;
            let end = (((frame + 1) as f64) * samples_per_frame).floor() as usize;
            let start = start.min(mono_frames);
            let end = end.clamp(start, mono_frames);
            let mut sum = 0.0;
            let mut count = 0_usize;
            for sample_index in start..end {
                let base = sample_index * channels;
                let mut mixed = 0.0;
                for channel in 0..channels {
                    mixed += mono[base + channel];
                }
                sum += (mixed / channels as f64).powi(2);
                count += 1;
            }
            *value = if count == 0 {
                0.0
            } else {
                (sum / count as f64).sqrt().clamp(0.0, 1.0)
            };
            cursor = end;
        }
        let _ = cursor;
        Ok(Self {
            fps_numerator,
            fps_denominator,
            duration_frames,
            rms,
        })
    }

    pub fn peak(&self) -> f64 {
        self.rms.iter().copied().fold(0.0, f64::max)
    }

    pub fn scale_track(&self, min: f64, max: f64) -> Animation {
        let mut keys = Vec::with_capacity(self.rms.len());
        // Each measured frame supplies its own key, including frame zero.
        for (frame, value) in self.rms.iter().enumerate() {
            keys.push(Keyframe::linear(
                frame as u32,
                min + (max - min) * value.clamp(0.0, 1.0),
            ));
        }
        if keys.is_empty() {
            keys.push(Keyframe::linear(0, min));
        }
        Animation::new("scale", keys)
    }

    /// Frame indices where normalized RMS first crosses `threshold`.
    pub fn beats(&self, threshold: f64) -> Vec<u32> {
        let mut beats = Vec::new();
        let mut above = false;
        for (frame, value) in self.rms.iter().enumerate() {
            let now = *value >= threshold;
            if now && !above {
                beats.push(frame as u32);
            }
            above = now;
        }
        beats
    }
}

/// Rectangular or circular layer mask with frame-evaluated transform tracks.
#[derive(Clone, Debug)]
pub struct Mask {
    /// `Some` makes this a circle centred on the mask position; width/height are then unused.
    radius: Option<f64>,
    width: f64,
    height: f64,
    x: f64,
    y: f64,
    invert: bool,
    animations: Vec<Animation>,
}

impl Mask {
    pub fn rect(width: f64, height: f64) -> Self {
        Self {
            radius: None,
            width,
            height,
            x: 0.0,
            y: 0.0,
            invert: false,
            animations: Vec::new(),
        }
    }
    /// Circle mask; `position` sets its centre, so scale tracks grow it from that centre.
    pub fn circle(radius: f64) -> Self {
        Self {
            radius: Some(radius),
            ..Self::rect(1.0, 1.0)
        }
    }
    pub fn position(mut self, x: f64, y: f64) -> Self {
        self.x = x;
        self.y = y;
        self
    }
    pub fn invert(mut self) -> Self {
        self.invert = true;
        self
    }
    pub fn animate(mut self, animation: Animation) -> Self {
        self.animations.push(animation);
        self
    }
    fn to_json(&self) -> Result<Value, String> {
        // Negated comparisons also reject NaN.
        if !(self.width > 0.0 && self.height > 0.0 && self.radius.is_none_or(|radius| radius > 0.0))
        {
            return Err("mask dimensions must be positive".into());
        }
        let content = match self.radius {
            Some(radius) => json!({"type": "circle", "radius": radius}),
            None => {
                json!({"type": "rect", "width": self.width, "height": self.height, "radius": 0.0})
            }
        };
        let mut animations = Vec::new();
        let mut seen = BTreeMap::new();
        for animation in &self.animations {
            if animation.keyframes.is_empty() {
                return Err(format!("mask has an empty `{}` track", animation.property));
            }
            if seen.insert(animation.property.clone(), ()).is_some() {
                return Err(format!(
                    "mask has duplicate `{}` tracks",
                    animation.property
                ));
            }
            animations.push(json!({
                "property": animation.property,
                "keyframes": animation.keyframes.iter().map(|key| json!({
                    "frame": key.frame, "value": key.value, "easing": key.easing.json(),
                })).collect::<Vec<_>>(),
            }));
        }
        Ok(json!({
            "content": content,
            "transform": {"x": self.x, "y": self.y, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
            "animations": animations,
            "invert": self.invert,
        }))
    }
}

/// A scene layer with a fluent builder. All frames are absolute
/// composition frames.
#[derive(Clone, Debug)]
pub struct Layer {
    highlight: Option<(u32, Color, rve_scene::KaraokeMode)>,
    attachment: Option<rve_scene::RigAttachment>,
    pub id: String,
    content: Content,
    color: Color,
    x: f64,
    y: f64,
    scale_x: f64,
    scale_y: f64,
    rotation_degrees: f64,
    opacity: f64,
    anchor: Option<[f64; 2]>,
    start_frame: u32,
    end_frame: u32,
    depth: Option<f64>,
    depth_keys: Vec<rve_scene::Keyframe>,
    effects: Vec<Effect>,
    gradient: Option<Gradient>,
    mask: Option<Mask>,
    animations: Vec<Animation>,
}

impl Layer {
    pub fn native(
        id: impl Into<String>,
        x: f64,
        y: f64,
        content: rve_scene::Content,
        color: Color,
    ) -> Self {
        let mut layer = Self::rect(id, x, y, 1.0, 1.0, color);
        layer.content = Content::Native(content.into());
        layer
    }

    pub fn attached(mut self, bone: impl Into<String>) -> Self {
        self.attachment = Some(rve_scene::RigAttachment {
            bone: bone.into(),
            mask_space: Default::default(),
        });
        self
    }

    pub fn rect(
        id: impl Into<String>,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        color: Color,
    ) -> Self {
        Self {
            id: id.into(),
            content: Content::Rect {
                width,
                height,
                radius: 0.0,
            },
            attachment: None,
            highlight: None,
            color,
            x,
            y,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation_degrees: 0.0,
            opacity: 1.0,
            anchor: None,
            start_frame: 0,
            end_frame: 0,
            depth: None,
            depth_keys: Vec::new(),
            effects: Vec::new(),
            gradient: None,
            mask: None,
            animations: Vec::new(),
        }
    }

    pub fn rounded_rect(
        id: impl Into<String>,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        radius: f64,
        color: Color,
    ) -> Self {
        let mut layer = Self::rect(id, x, y, width, height, color);
        layer.content = Content::Rect {
            width,
            height,
            radius,
        };
        layer
    }

    pub fn circle(id: impl Into<String>, x: f64, y: f64, radius: f64, color: Color) -> Self {
        let mut layer = Self::rect(id, x, y, 0.0, 0.0, color);
        layer.content = Content::Circle { radius };
        layer
    }

    pub fn text(
        id: impl Into<String>,
        text: impl Into<String>,
        x: f64,
        y: f64,
        size: f64,
        color: Color,
        font: impl Into<String>,
    ) -> Self {
        let mut layer = Self::rect(id, x, y, 0.0, 0.0, color);
        layer.content = Content::Text {
            text: text.into(),
            font: font.into(),
            size,
            max_width: 900.0,
        };
        layer
    }

    pub fn max_width(mut self, width: f64) -> Self {
        if let Content::Text { max_width, .. } = &mut self.content {
            *max_width = width;
        }
        self
    }

    /// Keep the shaped text fixed and bind consecutive cues at compile time.
    pub fn highlight_words(
        mut self,
        first: u32,
        active: Color,
        mode: rve_scene::KaraokeMode,
    ) -> Self {
        self.highlight = Some((first, active, mode));
        self
    }

    fn bind_words(&self, audio: Option<&Audio>, output: &mut Value) -> Result<(), String> {
        let Some((first, active, mode)) = self.highlight else {
            return Ok(());
        };
        let Content::Text { text, .. } = &self.content else {
            return Err("word highlighting requires text".into());
        };
        let cues = &audio
            .ok_or("word highlighting requires root audio cues")?
            .word_cues;
        let mut bindings = Vec::new();
        let mut rest = text.trim_start();
        // Advance by exact UTF-8 bytes. Repeated words retain distinct times.
        while !rest.is_empty() {
            let index = first
                .checked_add(u32::try_from(bindings.len()).map_err(|_| "too many cues")?)
                .ok_or("cue index overflow")?;
            let cue = cues
                .get(index as usize)
                .ok_or_else(|| format!("{} missing cue {index}", self.id))?;
            let start = text.len() - rest.len();
            if cue.text.is_empty() || cue.text.contains(['\r', '\n']) {
                return Err(format!("invalid cue {index}"));
            }
            rest = rest
                .strip_prefix(&cue.text)
                .ok_or_else(|| format!("{} mismatched cue {index} at byte {start}", self.id))?;
            bindings.push(rve_scene::WordBinding {
                cue_index: index,
                byte_start: u32::try_from(start).map_err(|_| "caption too long")?,
                byte_end: u32::try_from(text.len() - rest.len()).map_err(|_| "caption too long")?,
            });
            rest = rest.trim_start();
        }
        if bindings.is_empty() {
            return Err("empty highlighted caption".into());
        }
        let base = self.color.0.map(|x| x as f32);
        output["karaoke"] = json!(rve_scene::Karaoke {
            clock: rve_scene::KaraokeClock::RootAudioWordCues {},
            bindings,
            mode,
            before_color: base,
            active_color: active.0.map(|x| x as f32),
            after_color: base,
        });
        Ok(())
    }

    pub fn opacity(mut self, opacity: f64) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn rotation(mut self, degrees: f64) -> Self {
        self.rotation_degrees = degrees;
        self
    }

    pub fn scale(mut self, x: f64, y: f64) -> Self {
        self.scale_x = x;
        self.scale_y = y;
        self
    }

    /// Set this layer's z depth for a composition camera. Absent means z = 0.
    pub fn depth(mut self, z: f64) -> Self {
        self.depth = Some(z);
        self
    }

    pub fn frames(mut self, start_frame: u32, end_frame: u32) -> Self {
        self.start_frame = start_frame;
        self.end_frame = end_frame;
        self
    }

    pub fn effect(mut self, effect: Effect) -> Self {
        self.effects.push(effect);
        self
    }

    pub fn gradient(mut self, gradient: Gradient) -> Self {
        self.gradient = Some(gradient);
        self
    }

    pub fn mask(mut self, mask: Mask) -> Self {
        self.mask = Some(mask);
        self
    }

    pub fn animate(mut self, animation: Animation) -> Self {
        // The envelope's uniform scale is represented by two scene tracks.
        if animation.property == "scale" {
            let mut x = animation.clone();
            x.property = "scale_x".into();
            let mut y = animation;
            y.property = "scale_y".into();
            self.animations.extend([x, y]);
        } else {
            self.animations.push(animation);
        }
        self
    }

    fn to_json(&self, duration: u32) -> Result<Value, String> {
        if self.id.trim().is_empty() {
            return Err("layer id must not be empty".into());
        }
        let end = if self.end_frame == 0 {
            duration
        } else {
            self.end_frame
        };
        if self.start_frame >= end {
            return Err(format!("layer `{}` has an empty frame window", self.id));
        }
        let content = match &self.content {
            Content::Native(value) => {
                serde_json::to_value(value.as_ref()).map_err(|e| e.to_string())?
            }
            Content::Rect {
                width,
                height,
                radius,
            } => {
                if *width <= 0.0 || *height <= 0.0 {
                    return Err(format!("layer `{}` rect has non-positive size", self.id));
                }
                json!({"type": "rect", "width": width, "height": height, "radius": radius})
            }
            Content::Circle { radius } => {
                if *radius <= 0.0 {
                    return Err(format!(
                        "layer `{}` circle has non-positive radius",
                        self.id
                    ));
                }
                json!({"type": "circle", "radius": radius})
            }
            Content::Composition { id } => json!({"type": "composition", "composition": id}),
            Content::Text {
                text,
                font,
                size,
                max_width,
            } => {
                if *size <= 0.0 {
                    return Err(format!("layer `{}` text has non-positive size", self.id));
                }
                json!({"type": "text", "text": text, "font": font, "size": size, "max_width": max_width})
            }
        };
        let mut seen = BTreeMap::new();
        let mut animations = Vec::with_capacity(self.animations.len());
        for animation in &self.animations {
            if animation.keyframes.is_empty() {
                return Err(format!(
                    "layer `{}` has an empty `{}` track",
                    self.id, animation.property
                ));
            }
            if seen.insert(animation.property.clone(), ()).is_some() {
                return Err(format!(
                    "layer `{}` has duplicate `{}` tracks",
                    self.id, animation.property
                ));
            }
            animations.push(json!({
                "property": animation.property,
                "keyframes": animation.keyframes.iter().map(|key| json!({
                    "frame": key.frame,
                    "value": key.value,
                    "easing": key.easing.json(),
                })).collect::<Vec<_>>(),
            }));
        }
        let mut object = json!({
            "id": self.id,
            "content": content,
            "color": self.color.json(),
            "transform": {
                "x": self.x,
                "y": self.y,
                "scale_x": self.scale_x,
                "scale_y": self.scale_y,
                "rotation_degrees": self.rotation_degrees,
                "opacity": self.opacity,
            },
            "animations": animations,
            "start_frame": self.start_frame,
            "end_frame": end,
        });
        if let Some(anchor) = self.anchor {
            object["transform"]["anchor"] = json!(anchor);
        }
        if let Some(attachment) = &self.attachment {
            object["rig_attachment"] = json!(attachment);
        }
        if let Some(z) = self.depth {
            object["depth"] = json!({"z": z});
            if !self.depth_keys.is_empty() {
                object["depth"]["keyframes"] = json!(self.depth_keys);
            }
        }
        if let Some(gradient) = &self.gradient {
            object["gradient"] = gradient.to_json()?;
        }
        if let Some(mask) = &self.mask {
            object["mask"] = mask.to_json()?;
        }
        if !self.effects.is_empty() {
            object["effects"] = Value::Array(
                self.effects
                    .iter()
                    .map(Effect::to_json)
                    .collect::<Result<_, _>>()?,
            );
        }
        Ok(object)
    }
}

#[derive(Clone, Debug)]
pub struct Font {
    pub id: String,
    pub path: String,
    pub family: String,
}

impl Font {
    pub fn new(id: impl Into<String>, path: impl Into<String>, family: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            path: path.into(),
            family: family.into(),
        }
    }
}

/// A PCM audio asset and tracks for the native scene audio mixer. The engine
/// still publishes a separate WAV today; single-file PCM MP4 muxing remains a
/// separate engine task.
#[derive(Clone, Debug)]
pub struct Audio {
    word_cues: Vec<rve_scene::AudioWordCue>,
    sample_rate: u32,
    channels: u32,
    assets: Vec<(String, String)>,
    tracks: Vec<AudioTrack>,
}

#[derive(Clone, Debug)]
pub struct AudioTrack {
    pub id: String,
    pub asset: String,
    pub start_frame: u32,
    pub end_frame: u32,
    pub source_start_sample: u64,
    pub source_end_sample: u64,
    pub gain: f64,
    pub fade_in_samples: u32,
    pub fade_out_samples: u32,
    pub channel_map: Vec<Vec<f64>>,
    pub looped: bool,
}

impl Audio {
    pub fn new(sample_rate: u32, channels: u32) -> Self {
        Self {
            word_cues: Vec::new(),
            sample_rate,
            channels,
            assets: Vec::new(),
            tracks: Vec::new(),
        }
    }
    pub fn asset(mut self, id: impl Into<String>, path: impl Into<String>) -> Self {
        self.assets.push((id.into(), path.into()));
        self
    }
    pub fn track(mut self, track: AudioTrack) -> Self {
        self.tracks.push(track);
        self
    }
    /// Add spoken text on the output sample clock, with an exclusive end.
    pub fn word(mut self, text: impl Into<String>, start_sample: u64, end_sample: u64) -> Self {
        self.word_cues.push(rve_scene::AudioWordCue {
            text: text.into(),
            start_sample,
            end_sample,
        });
        self
    }
    fn to_json(&self) -> Result<Value, String> {
        if self.sample_rate == 0 || self.channels == 0 {
            return Err("audio sample rate and channels must be positive".into());
        }
        let silent = !self.word_cues.is_empty() && self.assets.is_empty() && self.tracks.is_empty();
        if !silent && (self.assets.is_empty() || self.tracks.is_empty()) {
            return Err("audio needs at least one asset and one track".into());
        }
        let mut json = json!({
            "sample_rate": self.sample_rate,
            "channels": self.channels,
            "assets": self.assets.iter().map(|(id, path)| json!({"id": id, "path": path})).collect::<Vec<_>>(),
            "tracks": self.tracks.iter().map(|track| json!({
                "id": track.id,
                "asset": track.asset,
                "start_frame": track.start_frame,
                "end_frame": track.end_frame,
                "source_start_sample": track.source_start_sample,
                "source_end_sample": track.source_end_sample,
                "gain": track.gain,
                "fade_in_samples": track.fade_in_samples,
                "fade_out_samples": track.fade_out_samples,
                "channel_map": track.channel_map,
                "loop": track.looped,
            })).collect::<Vec<_>>(),
        });
        if !self.word_cues.is_empty() {
            json["word_cues"] = json!(self.word_cues);
        }
        Ok(json)
    }
}

/// Optional perspective camera for a 2D composition. This is the native
/// equivalent of Remotion's camera/Three.js layer, Motion Canvas camera nodes
/// and Manim's moving camera: it is deterministic and frame-evaluated.
#[derive(Clone, Debug)]
pub struct Camera {
    position: [f64; 3],
    orthographic: Option<f64>,
    focal_length_px: f64,
    near: f64,
    far: f64,
    animations: Vec<Animation>,
}

impl Camera {
    /// Identity camera for a canvas: centered, focal length equal to width,
    /// z = -width. Layers at depth 0 render at their authored coordinates.
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            position: [width / 2.0, height / 2.0, -width],
            orthographic: None,
            focal_length_px: width,
            near: 1.0,
            far: 100_000.0,
            animations: Vec::new(),
        }
    }

    pub fn distance(mut self, distance: f64) -> Self {
        self.position[2] = -distance;
        self
    }

    pub fn focal_length(mut self, pixels: f64) -> Self {
        self.focal_length_px = pixels;
        self
    }

    pub fn clip(mut self, near: f64, far: f64) -> Self {
        self.near = near;
        self.far = far;
        self
    }

    pub fn animate(mut self, animation: Animation) -> Self {
        self.animations.push(animation);
        self
    }

    fn to_json(&self) -> Result<Value, String> {
        if self.focal_length_px <= 0.0 || self.near <= 0.0 || self.far <= self.near {
            return Err("camera focal length and clip planes are invalid".into());
        }
        let mut seen = BTreeMap::new();
        let mut animations = Vec::new();
        for animation in &self.animations {
            if animation.keyframes.is_empty() {
                return Err(format!(
                    "camera has an empty `{}` track",
                    animation.property
                ));
            }
            if seen.insert(animation.property.clone(), ()).is_some() {
                return Err(format!(
                    "camera has duplicate `{}` tracks",
                    animation.property
                ));
            }
            animations.push(json!({
                "property": animation.property,
                "keyframes": animation.keyframes.iter().map(|key| json!({
                    "frame": key.frame,
                    "value": key.value,
                    "easing": key.easing.json(),
                })).collect::<Vec<_>>(),
            }));
        }
        let projection = match self.orthographic {
            Some(scale) => json!({"type":"orthographic","pixels_per_unit":scale}),
            None => json!({"type":"perspective","focal_length_px":self.focal_length_px}),
        };
        Ok(json!({
            "position": self.position,
            "projection": projection,
            "near": self.near,
            "far": self.far,
            "order": "depth",
            "animations": animations,
        }))
    }
}

/// A named limb pose, in degrees. Used by [`Actor::pose`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Pose {
    pub head: f64,
    pub torso: f64,
    pub arm_l: f64,
    pub arm_r: f64,
    pub leg_l: f64,
    pub leg_r: f64,
}

impl Pose {
    pub const fn new(
        head: f64,
        torso: f64,
        arm_l: f64,
        arm_r: f64,
        leg_l: f64,
        leg_r: f64,
    ) -> Self {
        Self {
            head,
            torso,
            arm_l,
            arm_r,
            leg_l,
            leg_r,
        }
    }
    pub const fn guard() -> Self {
        Self::new(0.0, 0.0, -45.0, 35.0, 0.0, 0.0)
    }
    pub const fn aim() -> Self {
        Self::new(-4.0, 0.0, 20.0, -80.0, 0.0, 0.0)
    }
    pub const fn hit() -> Self {
        Self::new(18.0, -12.0, 40.0, -20.0, 0.0, 8.0)
    }
}

/// Native transition between two films.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Fade,
    WhipLeft,
    WhipRight,
    SlideLeft,
    SlideRight,
    Zoom,
    WipeLeft,
    WipeRight,
    SlideUp,
    SlideDown,
    WipeUp,
    WipeDown,
    /// Reverse of `Zoom`: the outgoing surface grows while the incoming one settles from small.
    ZoomOut,
    /// Circle mask growing from the centre of the incoming surface.
    Iris,
}

impl Transition {
    fn is_wipe(self) -> bool {
        matches!(
            self,
            Self::WipeLeft | Self::WipeRight | Self::WipeUp | Self::WipeDown | Self::Iris
        )
    }
}

/// A complete code-first composition. `compile()` returns a scene document;
/// `save()` writes it for `rve validate`/`rve render`.
#[derive(Clone, Debug)]
pub struct Film {
    assets: Vec<rve_scene::Asset>,
    rig: Option<rve_scene::Rig>,
    name: String,
    width: u32,
    height: u32,
    fps: u32,
    duration_frames: u32,
    background: Color,
    // Conservative proof that every frame has an opaque base surface.
    guaranteed_opaque: bool,
    // Fade and wipe need their own opaque child surfaces even inside another film.
    requires_opaque_backgrounds: bool,
    fonts: Vec<Font>,
    layers: Vec<Layer>,
    groups: Vec<FilmGroup>,
    camera: Option<Camera>,
    audio: Option<Audio>,
}

// A group retains the child visual and its clock until Scene lowering.
#[derive(Clone, Debug)]
struct FilmGroup {
    film: Box<Film>,
    placement: Layer,
    background_policy: GroupBackground,
}

// The complete composition tree shares IDs, fonts and resource budgets.
struct CompileVisualState<'a> {
    assets: BTreeMap<String, rve_scene::Asset>,
    compositions: Vec<Value>,
    next_id: u64,
    fonts: &'a [Font],
    layer_count: usize,
    composition_count: usize,
}

// Parallel preserves nested visuals of its first child while suppressing overlay backgrounds.
#[derive(Clone, Copy, Debug)]
enum GroupBackground {
    Keep,
    RootOnly,
    Recursive,
}

impl FilmGroup {
    fn new(film: Film, start: u32, end: u32, background_policy: GroupBackground) -> Self {
        let placement =
            Layer::rect("group", 0.0, 0.0, 1.0, 1.0, Color::rgb(1.0, 1.0, 1.0)).frames(start, end);
        Self {
            film: Box::new(film),
            placement,
            background_policy,
        }
    }
}

// Child tracks cannot be silently truncated: that would change their easing curve.
fn validate_film_tracks(tracks: &[Animation], duration: u32, owner: &str) -> Result<(), String> {
    for track in tracks {
        if track.keyframes.iter().any(|key| key.frame > duration) {
            return Err(format!(
                "`{owner}` track `{}` has a keyframe beyond its film duration; trim or retime it before grouping",
                track.property
            ));
        }
    }
    Ok(())
}

fn merge_film_fonts(
    fonts: &mut Vec<Font>,
    incoming: &[Font],
    operation: &str,
) -> Result<(), String> {
    for font in incoming {
        // A shared ID may not silently resolve to a different file or family.
        if let Some(existing) = fonts.iter().find(|existing| existing.id == font.id) {
            if existing.path != font.path || existing.family != font.family {
                return Err(format!(
                    "conflicting {operation} font definition for id '{}'",
                    font.id
                ));
            }
        } else {
            fonts.push(font.clone());
        }
    }
    Ok(())
}

impl Film {
    pub fn new(width: u32, height: u32, fps: u32, duration_frames: u32) -> Self {
        Self {
            name: "Untitled Rust composition".into(),
            assets: Vec::new(),
            rig: None,
            width,
            height,
            fps,
            duration_frames,
            background: Color::rgb(0.02, 0.025, 0.035),
            guaranteed_opaque: true,
            requires_opaque_backgrounds: false,
            fonts: Vec::new(),
            layers: Vec::new(),
            groups: Vec::new(),
            camera: None,
            audio: None,
        }
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    pub fn asset(mut self, asset: rve_scene::Asset) -> Self {
        self.assets.push(asset);
        self
    }

    pub fn rig(mut self, rig: rve_scene::Rig) -> Self {
        self.rig = Some(rig);
        self
    }

    pub fn validated_scene(&self) -> Result<rve_scene::Scene, String> {
        let bytes = serde_json::to_vec(&self.compile()?).map_err(|e| e.to_string())?;
        let scene = rve_scene::parse_scene_bytes(&bytes).map_err(|e| e.to_string())?;
        scene.validate().map_err(|errors| format!("{errors:?}"))?;
        Ok(scene)
    }

    /// Set this film's root background; nested films retain their own backgrounds.
    pub fn background(mut self, color: Color) -> Self {
        self.background = color;
        self.guaranteed_opaque = color.0[3] == 1.0;
        self
    }

    pub fn font(mut self, font: Font) -> Self {
        self.fonts.push(font);
        self
    }

    /// Set the root camera; on a grouped film this projects its group instances.
    #[allow(clippy::should_implement_trait)]
    pub fn camera(mut self, camera: Camera) -> Self {
        // A root camera can move groups away from a transparent background.
        if self.background.0[3] != 1.0 {
            self.guaranteed_opaque = false;
        }
        self.camera = Some(camera);
        self
    }

    pub fn audio(mut self, audio: Audio) -> Self {
        self.audio = Some(audio);
        self
    }

    /// Schedule visuals and sound from one contact, line or counter change.
    pub fn cue(
        mut self,
        start: u32,
        end: u32,
        layers: Vec<Layer>,
        sounds: Vec<AudioTrack>,
    ) -> Result<Self, String> {
        if start >= end || end > self.duration_frames || (layers.is_empty() && sounds.is_empty()) {
            return Err("expected a nonempty cue within the film".into());
        }
        let span = end - start;
        for mut layer in layers {
            // Only layer-local transforms and masks move. Rig and word clocks stay global.
            if layer.end_frame == 0 {
                layer.end_frame = span;
            }
            if layer.start_frame >= layer.end_frame || layer.end_frame > span {
                return Err(format!("{} outside cue", layer.id));
            }
            for track in layer
                .animations
                .iter_mut()
                .chain(layer.mask.iter_mut().flat_map(|m| m.animations.iter_mut()))
            {
                for key in &mut track.keyframes {
                    if key.frame > span {
                        return Err(format!("{} key outside cue", layer.id));
                    }
                    key.frame += start;
                }
            }
            layer.start_frame += start;
            layer.end_frame += start;
            self.layers.push(layer);
        }
        for mut track in sounds {
            let audio = self
                .audio
                .as_mut()
                .ok_or("declare audio assets before scheduling sound")?;
            // Allow tails across the next picture cut, never past the end of the film.
            if track.start_frame >= span
                || track.start_frame >= track.end_frame
                || track.end_frame > self.duration_frames - start
            {
                return Err(format!("invalid sound timing for {}", track.id));
            }
            track.start_frame += start;
            track.end_frame += start;
            audio.tracks.push(track);
        }
        Ok(self)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, layer: Layer) -> Self {
        self.layers.push(layer);
        self
    }

    pub fn actor(mut self, actor: Actor) -> Self {
        self.layers.extend(actor.compile(self.duration_frames));
        self
    }

    /// Add a soft warm light leak using a native radial gradient plus bloom.
    pub fn light_leak(
        self,
        id: impl Into<String>,
        center: [f64; 2],
        radius: f64,
        start: u32,
        end: u32,
        tint: Color,
    ) -> Self {
        let duration = end.saturating_sub(start).max(1);
        let layer = Layer::circle(id, center[0], center[1], radius, Color::hex("#ffffff"))
            .frames(start, end)
            .opacity(0.0)
            .gradient(Gradient::radial(
                [0.0, 0.0],
                radius.max(1.0),
                vec![
                    GradientStop {
                        offset: 0.0,
                        color: Color::rgba(tint.0[0], tint.0[1], tint.0[2], 0.78),
                    },
                    GradientStop {
                        offset: 1.0,
                        color: Color::rgba(tint.0[0], tint.0[1], tint.0[2], 0.0),
                    },
                ],
            ))
            .effect(Effect::bloom(0.35, 0.2, 9.0, 0.7))
            .animate(Animation::linear(
                "opacity",
                [
                    (start, 0.0),
                    (start + duration / 4, 1.0),
                    (end - duration / 4, 0.6),
                    (end, 0.0),
                ],
            ));
        self.add(layer)
    }

    /// Add a full-frame vignette: transparent center, darkened edges.
    pub fn vignette(self, id: impl Into<String>, strength: f64) -> Self {
        let strength = strength.clamp(0.0, 1.0);
        let width = f64::from(self.width);
        let height = f64::from(self.height);
        let layer = Layer::rect(id, 0.0, 0.0, width, height, Color::hex("#ffffff")).gradient(
            Gradient::radial(
                [width / 2.0, height / 2.0],
                width.max(height) * 0.72,
                vec![
                    GradientStop {
                        offset: 0.0,
                        color: Color::rgba(1.0, 1.0, 1.0, 0.0),
                    },
                    GradientStop {
                        offset: 0.62,
                        color: Color::rgba(1.0, 1.0, 1.0, 0.0),
                    },
                    GradientStop {
                        offset: 1.0,
                        color: Color::rgba(0.0, 0.0, 0.0, strength),
                    },
                ],
            ),
        );
        self.add(layer)
    }

    /// Add a title-card style text layer with a simple fade in/out.
    #[allow(clippy::too_many_arguments)]
    pub fn title(
        self,
        id: impl Into<String>,
        text: impl Into<String>,
        x: f64,
        y: f64,
        size: f64,
        color: Color,
        font: impl Into<String>,
        start: u32,
        end: u32,
    ) -> Self {
        let layer = Layer::text(id, text, x, y, size, color, font)
            .frames(start, end)
            .opacity(0.0)
            .animate(Animation::linear(
                "opacity",
                [
                    (start, 0.0),
                    (start + 8.min(end - start), 1.0),
                    (end.saturating_sub(8).max(start + 1), 1.0),
                    (end, 0.0),
                ],
            ));
        self.add(layer)
    }

    /// Move a separate foreground canvas across an existing shot. Add captions
    /// after this call so they remain above the moving surface and its camera.
    pub fn foreground(
        self,
        artwork: Film,
        start: u32,
        from: [f64; 2],
        to: [f64; 2],
    ) -> Result<Self, String> {
        let end = start
            .checked_add(artwork.duration_frames)
            .ok_or("foreground timing overflow")?;
        if artwork.duration_frames == 0
            || end > self.duration_frames
            || artwork.width == 0
            || artwork.height == 0
            || self.fps == 0
            || self.fps != artwork.fps
            || from.iter().chain(&to).any(|v| !v.is_finite())
        {
            return Err("foreground needs finite positions, matching fps and a nonempty window inside the shot".into());
        }
        if self.audio.is_some() || artwork.audio.is_some() {
            return Err("attach audio to the assembled shot after foreground placement".into());
        }
        let duration = self.duration_frames;
        let mut result = Film::new(self.width, self.height, self.fps, duration)
            .background(Color::rgba(0., 0., 0., 0.))
            .name(self.name.clone());
        merge_film_fonts(&mut result.fonts, &self.fonts, "foreground")?;
        merge_film_fonts(&mut result.fonts, &artwork.fonts, "foreground")?;
        result.guaranteed_opaque = self.guaranteed_opaque;
        result.requires_opaque_backgrounds =
            self.requires_opaque_backgrounds || artwork.requires_opaque_backgrounds;
        // Keep the original sky under the action and the overlay's alpha holes.
        result
            .groups
            .push(FilmGroup::new(self, 0, duration, GroupBackground::Keep));
        let mut front = FilmGroup::new(artwork, start, end, GroupBackground::Keep);
        for (i, property) in ["x", "y"].into_iter().enumerate() {
            // These keys run on the parent clock. The child starts at local zero.
            front.placement.animations.push(Animation::linear(
                property,
                [(start, from[i]), (end, to[i])],
            ));
        }
        result.groups.push(front);
        Ok(result)
    }

    /// Concatenate isolated visuals, each with its own local clock and background.
    pub fn sequence(films: impl IntoIterator<Item = Film>) -> Result<Self, String> {
        let films: Vec<_> = films.into_iter().collect();
        let first = films.first().ok_or("sequence needs at least one film")?;
        let (width, height, fps) = (first.width, first.height, first.fps);
        let mut fonts = Vec::new();
        let mut groups = Vec::new();
        let mut opaque = true;
        let mut offset = 0_u32;
        for film in films {
            if (film.width, film.height, film.fps) != (width, height, fps) {
                return Err("sequence films must share width, height and fps".into());
            }
            if film.audio.is_some() {
                return Err("audio is not yet supported in a sequence".into());
            }
            merge_film_fonts(&mut fonts, &film.fonts, "sequence")?;
            opaque &= film.guaranteed_opaque;
            let end = offset
                .checked_add(film.duration_frames)
                .ok_or("sequence duration overflow")?;
            groups.push(FilmGroup::new(film, offset, end, GroupBackground::Keep));
            offset = end;
        }
        let mut result = Film::new(width, height, fps, offset);
        result.background = Color::rgba(0.0, 0.0, 0.0, 0.0);
        result.guaranteed_opaque = opaque;
        result.fonts = fonts;
        result.groups = groups;
        Ok(result)
    }

    /// Play both alternatives independently, then replay their openings side by side.
    pub fn choice_reel(
        self,
        alternatives: [Film; 2],
        labels: [&str; 2],
        question: &str,
        font: Font,
        seconds: u32,
    ) -> Result<Self, String> {
        let (width, height, fps) = (self.width, self.height, self.fps);
        let duration = fps.checked_mul(seconds).ok_or("countdown overflow")?;
        if duration == 0
            || seconds > 300
            || width == 0
            || height == 0
            || question.trim().is_empty()
            || labels.iter().any(|s| s.trim().is_empty())
            || labels[0].trim() == labels[1].trim()
        {
            return Err(
                "expected two distinct labels, a question and 1–300 countdown seconds".into(),
            );
        }
        if alternatives.iter().any(|f| f.duration_frames < duration) {
            return Err("each alternative must cover the entire countdown".into());
        }
        let (w, h) = (f64::from(width), f64::from(height));
        let unit = w.min(h);
        let white = Color::rgb(1., 1., 1.);
        let mut vote = Film::new(width, height, fps, duration)
            .background(Color::hex("#111523"))
            .font(font.clone());
        let text = |id: &str, message: &str, x, y, size, max_width, color| {
            Layer::text(id, message, x, y, size, color, &font.id).max_width(max_width)
        };
        vote = vote.add(text(
            "question",
            question,
            0.06 * w,
            0.08 * h,
            0.06 * unit,
            0.88 * w,
            white,
        ));
        let mut full = Vec::new();
        for (i, clip) in alternatives.into_iter().enumerate() {
            let (letter, color) = if i == 0 {
                ("A", Color::hex("#ffac75"))
            } else {
                ("B", Color::hex("#76dbff"))
            };
            let x = (0.06 + 0.46 * i as f64) * w;
            // Separate child clocks restart at zero. Keep labels outside the moving views.
            let mut panel = FilmGroup::new(clip.clone(), 0, duration, GroupBackground::Keep);
            panel.placement.x = x;
            panel.placement.y = 0.22 * h;
            panel.placement = panel.placement.scale(0.42, 0.42);
            vote.groups.push(panel);
            vote = vote
                .add(Layer::rect(
                    format!("accent-{letter}"),
                    x,
                    0.64 * h,
                    0.42 * w,
                    0.008 * h,
                    color,
                ))
                .add(text(
                    letter,
                    &format!("{letter}  {}", labels[i]),
                    x,
                    0.67 * h,
                    0.042 * unit,
                    0.42 * w,
                    color,
                ));
            // Keep the branch indicator in screen space even for camera-driven clips.
            let end = clip.duration_frames;
            let mut take = Self::sequence([clip])?;
            merge_film_fonts(&mut take.fonts, std::slice::from_ref(&font), "choice")?;
            take = take
                .add(Layer::rounded_rect(
                    "option-plate",
                    0.06 * w,
                    0.08 * h,
                    0.13 * unit,
                    0.13 * unit,
                    0.035 * unit,
                    Color::hex("#111523"),
                ))
                .add(
                    text(
                        "option",
                        letter,
                        0.06 * w + 0.036 * unit,
                        0.08 * h,
                        0.09 * unit,
                        0.16 * w,
                        color,
                    )
                    .frames(0, end),
                );
            full.push(take);
        }
        for s in 0..seconds {
            let remaining = seconds - s;
            vote = vote.add(
                text(
                    &format!("count-{s}"),
                    &format!("{:02}:{:02}", remaining / 60, remaining % 60),
                    0.41 * w,
                    0.81 * h,
                    0.058 * unit,
                    0.26 * w,
                    white,
                )
                .frames(s * fps, (s + 1) * fps),
            );
        }
        Self::sequence(std::iter::once(self).chain(full).chain([vote]))
    }

    /// Overlay visuals over the first root background, which persists for the full duration.
    /// The first child's nested backgrounds stay visible; later child backgrounds are suppressed.
    pub fn parallel(films: impl IntoIterator<Item = Film>) -> Result<Self, String> {
        let films: Vec<_> = films.into_iter().collect();
        let first = films
            .first()
            .ok_or("parallel composition needs at least one film")?;
        let (width, height, fps, background) =
            (first.width, first.height, first.fps, first.background);
        let mut fonts = Vec::new();
        let mut groups = Vec::new();
        let mut duration = 0_u32;
        for (index, film) in films.into_iter().enumerate() {
            if (film.width, film.height, film.fps) != (width, height, fps) {
                return Err("parallel films must share width, height and fps".into());
            }
            if film.audio.is_some() {
                return Err("audio is not yet supported in a parallel composition".into());
            }
            merge_film_fonts(&mut fonts, &film.fonts, "parallel")?;
            duration = duration.max(film.duration_frames);
            let end = film.duration_frames;
            // The parent paints the first root once; only later backgrounds are recursive overlays.
            let policy = if index == 0 {
                GroupBackground::RootOnly
            } else {
                GroupBackground::Recursive
            };
            groups.push(FilmGroup::new(film, 0, end, policy));
        }
        let mut result = Film::new(width, height, fps, duration);
        result.background = background;
        result.guaranteed_opaque = background.0[3] == 1.0;
        result.fonts = fonts;
        result.groups = groups;
        Ok(result)
    }

    /// Fade two opaque whole-film surfaces over `overlap` frames.
    pub fn crossfade(a: Film, b: Film, overlap: u32) -> Result<Self, String> {
        Self::transition(a, b, Transition::Fade, overlap)
    }

    /// Group fade uses source-over for opaque backgrounds; transparent mixes need a two-source primitive.
    pub fn transition(
        a: Film,
        b: Film,
        transition: Transition,
        overlap: u32,
    ) -> Result<Self, String> {
        if overlap == 0 {
            return Err("transition overlap must be positive".into());
        }
        if (a.width, a.height, a.fps) != (b.width, b.height, b.fps) {
            return Err("transition films must share width, height and fps".into());
        }
        if a.audio.is_some() || b.audio.is_some() {
            return Err("transitions do not yet support audio".into());
        }
        if overlap >= a.duration_frames || overlap >= b.duration_frames {
            return Err("transition overlap must be shorter than both films".into());
        }
        if (transition == Transition::Fade || transition.is_wipe())
            && (!a.guaranteed_opaque || !b.guaranteed_opaque)
        {
            return Err(
                "group fade and wipe currently require provably opaque film surfaces".into(),
            );
        }
        let start = a.duration_frames - overlap;
        let end = a.duration_frames;
        let duration = end
            .checked_add(b.duration_frames - overlap)
            .ok_or("transition duration overflow")?;
        let mut fonts = Vec::new();
        merge_film_fonts(&mut fonts, &a.fonts, "transition")?;
        merge_film_fonts(&mut fonts, &b.fonts, "transition")?;
        let (width, height, fps) = (a.width, a.height, a.fps);
        let mut outgoing = FilmGroup::new(a, 0, end, GroupBackground::Keep);
        let mut incoming = FilmGroup::new(b, start, duration, GroupBackground::Keep);
        let width_px = f64::from(width);
        let height_px = f64::from(height);
        match transition {
            Transition::Fade => {
                // The end key is the first frame after overlap, not its final sample.
                incoming
                    .placement
                    .animations
                    .push(Animation::linear("opacity", [(start, 0.0), (end, 1.0)]));
            }
            Transition::SlideLeft
            | Transition::SlideRight
            | Transition::WhipLeft
            | Transition::WhipRight => {
                let direction =
                    if matches!(transition, Transition::SlideLeft | Transition::WhipLeft) {
                        -1.0
                    } else {
                        1.0
                    };
                // The two whole surfaces move in opposite positions without changing child tracks.
                outgoing.placement.animations.push(Animation::linear(
                    "x",
                    [(0, 0.0), (start, 0.0), (end, direction * width_px)],
                ));
                incoming.placement.animations.push(Animation::linear(
                    "x",
                    [(start, -direction * width_px), (end, 0.0)],
                ));
                // Complementary curves keep both edges together even at shutter subsamples.
                if matches!(transition, Transition::WhipLeft | Transition::WhipRight) {
                    for surface in [&mut outgoing, &mut incoming] {
                        for key in &mut surface.placement.animations[0].keyframes {
                            key.easing = Easing::EaseInOut;
                        }
                    }
                }
            }
            Transition::SlideUp | Transition::SlideDown => {
                let direction = if transition == Transition::SlideUp {
                    -1.0
                } else {
                    1.0
                };
                outgoing.placement.animations.push(Animation::linear(
                    "y",
                    [(0, 0.0), (start, 0.0), (end, direction * height_px)],
                ));
                incoming.placement.animations.push(Animation::linear(
                    "y",
                    [(start, -direction * height_px), (end, 0.0)],
                ));
            }
            Transition::Zoom => {
                // The group origin is top-left, so use its local center as pivot.
                outgoing.placement.anchor = Some([width_px / 2.0, height_px / 2.0]);
                incoming.placement.anchor = Some([width_px / 2.0, height_px / 2.0]);
                for property in ["scale_x", "scale_y"] {
                    outgoing.placement.animations.push(Animation::linear(
                        property,
                        [(0, 1.0), (start, 1.0), (end, 0.82)],
                    ));
                    incoming
                        .placement
                        .animations
                        .push(Animation::linear(property, [(start, 1.18), (end, 1.0)]));
                }
                incoming
                    .placement
                    .animations
                    .push(Animation::linear("opacity", [(start, 0.0), (end, 1.0)]));
            }
            Transition::ZoomOut => {
                // Keep the same pivot when the transition is nested in another film.
                outgoing.placement.anchor = Some([width_px / 2.0, height_px / 2.0]);
                incoming.placement.anchor = Some([width_px / 2.0, height_px / 2.0]);
                for property in ["scale_x", "scale_y"] {
                    outgoing.placement.animations.push(Animation::linear(
                        property,
                        [(0, 1.0), (start, 1.0), (end, 1.18)],
                    ));
                    incoming
                        .placement
                        .animations
                        .push(Animation::linear(property, [(start, 0.82), (end, 1.0)]));
                }
                incoming
                    .placement
                    .animations
                    .push(Animation::linear("opacity", [(start, 0.0), (end, 1.0)]));
            }
            Transition::Iris => {
                // Half the diagonal covers every corner at scale 1; circles scale about their centre.
                let mut mask = Mask::circle(width_px.hypot(height_px) / 2.0)
                    .position(width_px / 2.0, height_px / 2.0);
                for property in ["scale_x", "scale_y"] {
                    mask = mask.animate(Animation::linear(
                        property,
                        [(0, 0.0), (start, 0.0), (end, 1.0)],
                    ));
                }
                incoming.placement.mask = Some(mask);
            }
            Transition::WipeLeft | Transition::WipeRight => {
                let origin = if transition == Transition::WipeLeft {
                    -width_px
                } else {
                    width_px
                };
                // The opaque outgoing surface fills partial mask coverage at the antialiased edge.
                let mask = Mask::rect(width_px, height_px)
                    .position(origin, 0.0)
                    .animate(Animation::linear(
                        "x",
                        [(0, origin), (start, origin), (end, 0.0)],
                    ));
                incoming.placement.mask = Some(mask);
            }
            Transition::WipeUp | Transition::WipeDown => {
                let origin = if transition == Transition::WipeUp {
                    -height_px
                } else {
                    height_px
                };
                let mask = Mask::rect(width_px, height_px)
                    .position(0.0, origin)
                    .animate(Animation::linear(
                        "y",
                        [(0, origin), (start, origin), (end, 0.0)],
                    ));
                incoming.placement.mask = Some(mask);
            }
        }
        let mut result = Film::new(width, height, fps, duration);
        result.background = Color::rgba(0.0, 0.0, 0.0, 0.0);
        result.guaranteed_opaque = transition == Transition::Fade || transition.is_wipe();
        result.requires_opaque_backgrounds = result.guaranteed_opaque;
        result.fonts = fonts;
        result.groups = vec![outgoing, incoming];
        Ok(result)
    }

    pub fn compile(&self) -> Result<Value, String> {
        if self.width == 0 || self.height == 0 {
            return Err("film dimensions must be positive".into());
        }
        if self.fps == 0 || self.duration_frames == 0 {
            return Err("film fps and duration must be positive".into());
        }
        let mut state = CompileVisualState {
            assets: BTreeMap::new(),
            compositions: Vec::new(),
            next_id: 0,
            fonts: &self.fonts,
            layer_count: 0,
            composition_count: 0,
        };
        let layers = self.compile_visual(&mut state, false, 0)?;
        // Always emit the current scene format for newly authored films.
        let schema_version = rve_scene::SCHEMA_VERSION;
        let mut object = json!({
            "schema_version": schema_version,
            "name": self.name,
            "width": self.width,
            "height": self.height,
            "fps": {"numerator": self.fps, "denominator": 1},
            "duration_frames": self.duration_frames,
            "background": self.background.json(),
            "fonts": self.fonts.iter().map(|font| json!({
                "id": font.id,
                "path": font.path,
                "family": font.family,
            })).collect::<Vec<_>>(),
            "layers": layers,
        });
        if !state.compositions.is_empty() {
            object["compositions"] = Value::Array(state.compositions);
        }
        if !state.assets.is_empty() {
            object["assets"] = json!(state.assets.into_values().collect::<Vec<_>>());
        }
        if let Some(rig) = &self.rig {
            object["rig"] = json!(rig);
        }
        if let Some(camera) = &self.camera {
            object["camera"] = camera.to_json()?;
        }
        if let Some(audio) = &self.audio {
            object["audio"] = audio.to_json()?;
        }
        Ok(object)
    }

    /// Apply the native shutter once, after assembling shots and static overlays.
    pub fn compile_exposed(
        &self,
        samples: u8,
        numerator: u32,
        denominator: u32,
    ) -> Result<Value, String> {
        let mut document = self.compile()?;
        document["output"] = json!({"temporal":{"type":"motion_blur","samples":samples,"shutter":{"numerator":numerator,"denominator":denominator},"boundary":"clamp"}});
        // Use the scene validator for the exposure limits and cross-feature constraints.
        let scene = rve_scene::parse_scene_bytes(
            &serde_json::to_vec(&document).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        scene.validate().map_err(|errors| format!("{errors:?}"))?;
        Ok(document)
    }

    // Each child stays isolated so its animation, mask and effect clocks remain local.
    fn compile_visual(
        &self,
        state: &mut CompileVisualState<'_>,
        suppress_backgrounds: bool,
        depth: usize,
    ) -> Result<Vec<Value>, String> {
        // Assets are global even when a film is nested several clocks deep.
        for asset in &self.assets {
            if let Some(previous) = state.assets.insert(asset.id.clone(), asset.clone())
                && previous != *asset
            {
                return Err(format!("conflicting visual asset {}", asset.id));
            }
        }
        if self.width == 0 || self.height == 0 || self.fps == 0 || self.duration_frames == 0 {
            return Err("film dimensions, fps and duration must be positive".into());
        }
        if suppress_backgrounds && self.requires_opaque_backgrounds {
            return Err("parallel overlay cannot suppress the opaque child backgrounds required by a nested fade or wipe".into());
        }
        // Bound nested work before emitting a document that cannot be admitted.
        let own_layers = self
            .layers
            .len()
            .checked_add(self.groups.len())
            .ok_or("film layer count overflow")?;
        state.layer_count = state
            .layer_count
            .checked_add(own_layers)
            .ok_or("film layer count overflow")?;
        if state.layer_count > 4096 {
            return Err("film exceeds the 4096 expanded layer limit".into());
        }
        if depth > 16 {
            return Err("film exceeds the composition depth limit of 16".into());
        }
        if let Some(camera) = &self.camera {
            validate_film_tracks(&camera.animations, self.duration_frames, "camera")?;
        }
        let mut ids = BTreeMap::new();
        for layer in &self.layers {
            validate_film_tracks(&layer.animations, self.duration_frames, &layer.id)?;
            if let Some(mask) = &layer.mask {
                validate_film_tracks(&mask.animations, self.duration_frames, &layer.id)?;
            }
            if ids.insert(layer.id.clone(), ()).is_some() {
                return Err(format!("duplicate layer id `{}`", layer.id));
            }
            if let Content::Text { font, .. } = &layer.content
                && !state.fonts.iter().any(|entry| entry.id == *font)
            {
                return Err(format!(
                    "layer `{}` references undeclared font `{font}`",
                    layer.id
                ));
            }
        }
        let mut layers = Vec::with_capacity(own_layers);
        for group in &self.groups {
            let id = loop {
                let candidate = format!("rve_group_{}", state.next_id);
                state.next_id = state
                    .next_id
                    .checked_add(1)
                    .ok_or("composition ID overflow")?;
                if !ids.contains_key(&candidate) {
                    ids.insert(candidate.clone(), ());
                    break candidate;
                }
            };
            if state.composition_count >= 256 {
                return Err("film exceeds the 256 composition limit".into());
            }
            state.composition_count += 1;
            let film = &group.film;
            let suppress_child_backgrounds = suppress_backgrounds
                || matches!(group.background_policy, GroupBackground::Recursive);
            let suppress_child_root = suppress_child_backgrounds
                || matches!(group.background_policy, GroupBackground::RootOnly);
            // Recursive overlays reach descendants; root-only suppression retains nested visuals.
            let child_layers = film.compile_visual(state, suppress_child_backgrounds, depth + 1)?;
            let background = if suppress_child_root {
                Color::rgba(0.0, 0.0, 0.0, 0.0)
            } else {
                film.background
            };
            let mut definition = json!({
                "id": id,
                "width": film.width,
                "height": film.height,
                "duration_frames": film.duration_frames,
                "background": background.json(),
                "layers": child_layers,
            });
            if let Some(camera) = &film.camera {
                definition["camera"] = camera.to_json()?;
            }
            if let Some(rig) = &film.rig {
                definition["rig"] = json!(rig);
            }
            state.compositions.push(definition);
            let mut placement = group.placement.clone();
            placement.id = id.clone();
            placement.content = Content::Composition { id };
            layers.push(placement.to_json(self.duration_frames)?);
        }
        for layer in &self.layers {
            if layer.end_frame != 0 && layer.start_frame >= layer.end_frame {
                return Err(format!("layer `{}` has an empty frame window", layer.id));
            }
            // Child windows are clipped to their owning visual, never their parent timeline.
            if layer.start_frame >= self.duration_frames {
                continue;
            }
            let mut clipped = layer.clone();
            if clipped.end_frame > self.duration_frames {
                clipped.end_frame = self.duration_frames;
            }
            let mut output = clipped.to_json(self.duration_frames)?;
            clipped.bind_words(self.audio.as_ref(), &mut output)?;
            layers.push(output);
        }
        Ok(layers)
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let json = self.compile()?;
        let bytes = serde_json::to_vec_pretty(&json).map_err(|error| error.to_string())?;
        std::fs::write(path, bytes).map_err(|error| error.to_string())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Arm {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub enum Leg {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub struct ActorStyle {
    pub body: Color,
    pub trim: Color,
    pub visor: Color,
    pub scale: f64,
}

impl Default for ActorStyle {
    fn default() -> Self {
        Self {
            body: Color::hex("#e8a34a"),
            trim: Color::hex("#6d401d"),
            visor: Color::hex("#bff7ff"),
            scale: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
enum Action {
    Walk {
        to_x: f64,
        start: u32,
        duration: u32,
    },
    Punch {
        arm: Arm,
        start: u32,
        duration: u32,
    },
    Kick {
        leg: Leg,
        start: u32,
        duration: u32,
    },
    Fall {
        start: u32,
        duration: u32,
    },
    Pose {
        pose: Pose,
        start: u32,
        duration: u32,
    },
    Crouch {
        start: u32,
        duration: u32,
    },
    Jump {
        start: u32,
        duration: u32,
    },
    Hit {
        start: u32,
        duration: u32,
    },
}

#[derive(Clone, Copy, Debug)]
struct Flash {
    start: u32,
    duration: u32,
}

/// A procedural blocky actor. It needs no external character asset: its parts
/// are generated as scene rectangles and its actions become keyframes.
#[derive(Clone, Debug)]
pub struct Actor {
    id: String,
    x: f64,
    y: f64,
    style: ActorStyle,
    weapon: bool,
    actions: Vec<Action>,
    flashes: Vec<Flash>,
}

impl Actor {
    pub fn new(id: impl Into<String>, x: f64, y: f64) -> Self {
        Self {
            id: id.into(),
            x,
            y,
            style: ActorStyle::default(),
            weapon: false,
            actions: Vec::new(),
            flashes: Vec::new(),
        }
    }

    pub fn style(mut self, style: ActorStyle) -> Self {
        self.style = style;
        self
    }

    /// Give the actor a blocky sidearm; `shoot` flashes move to the muzzle.
    pub fn armed(mut self) -> Self {
        self.weapon = true;
        self
    }

    pub fn crouch(mut self, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Crouch { start, duration });
        self
    }

    pub fn jump(mut self, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Jump { start, duration });
        self
    }

    pub fn hit(mut self, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Hit { start, duration });
        self
    }

    pub fn walk_to(mut self, to_x: f64, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Walk {
            to_x,
            start,
            duration,
        });
        self
    }

    pub fn punch(mut self, arm: Arm, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Punch {
            arm,
            start,
            duration,
        });
        self
    }

    pub fn kick(mut self, leg: Leg, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Kick {
            leg,
            start,
            duration,
        });
        self
    }

    pub fn fall(mut self, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Fall { start, duration });
        self
    }

    /// Blend all limbs to a named pose at an absolute frame, then hold it.
    pub fn pose(mut self, pose: Pose, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Pose {
            pose,
            start,
            duration,
        });
        self
    }

    pub fn shoot(mut self, start: u32, duration: u32) -> Self {
        self.actions.push(Action::Punch {
            arm: Arm::Right,
            start,
            duration,
        });
        self.flashes.push(Flash { start, duration });
        self
    }

    fn compile(&self, film_duration: u32) -> Vec<Layer> {
        let scale = self.style.scale;
        let s = |value: f64| value * scale;
        let mut base = vec![
            ("torso", -35.0, -220.0, 70.0, 130.0, self.style.body),
            ("head", -24.0, -278.0, 48.0, 48.0, self.style.body),
            ("arm_l", -51.0, -210.0, 16.0, 100.0, self.style.body),
            ("arm_r", 35.0, -210.0, 16.0, 100.0, self.style.body),
            ("leg_l", -26.0, -105.0, 24.0, 100.0, self.style.body),
            ("leg_r", 2.0, -105.0, 24.0, 100.0, self.style.body),
            ("visor", -16.0, -262.0, 32.0, 10.0, self.style.visor),
            ("chest", -17.0, -185.0, 34.0, 22.0, self.style.trim),
        ];
        if self.weapon {
            base.push(("weapon", 48.0, -195.0, 48.0, 12.0, Color::hex("#1b1e25")));
        }
        let duration = film_duration.max(1);
        let mut parts = Vec::new();
        for (name, dx, dy, width, height, color) in base {
            let x = self.x + s(dx);
            let y = self.y + s(dy);
            let mut transforms: BTreeMap<&str, Vec<Keyframe>> = BTreeMap::new();
            transforms.insert(
                "x",
                vec![Keyframe::linear(0, x), Keyframe::linear(duration, x)],
            );
            transforms.insert(
                "y",
                vec![Keyframe::linear(0, y), Keyframe::linear(duration, y)],
            );
            parts.push((name, x, y, s(width), s(height), color, transforms));
        }
        for action in &self.actions {
            match *action {
                Action::Walk {
                    to_x,
                    start,
                    duration: span,
                } => {
                    for part in &mut parts {
                        let base_x = part.1;
                        let delta = to_x - self.x;
                        part.6
                            .entry("x")
                            .or_insert_with(|| {
                                vec![
                                    Keyframe::linear(0, base_x),
                                    Keyframe::linear(film_duration, base_x),
                                ]
                            })
                            .extend([
                                Keyframe::new(start, base_x),
                                Keyframe::new(start + span, base_x + delta),
                                Keyframe::new(film_duration, base_x + delta),
                            ]);
                    }
                }
                Action::Punch {
                    arm,
                    start,
                    duration: span,
                } => {
                    let part_name = match arm {
                        Arm::Left => "arm_l",
                        Arm::Right => "arm_r",
                    };
                    if let Some(part) = parts.iter_mut().find(|part| part.0 == part_name) {
                        let angle = match arm {
                            Arm::Left => 85.0,
                            Arm::Right => -100.0,
                        };
                        part.6
                            .entry("rotation_degrees")
                            .or_insert_with(|| {
                                vec![
                                    Keyframe::linear(0, 0.0),
                                    Keyframe::linear(film_duration, 0.0),
                                ]
                            })
                            .extend([
                                Keyframe::new(start, 0.0),
                                Keyframe::new(start + span / 2, angle),
                                Keyframe::new(start + span, 0.0),
                            ]);
                    }
                }
                Action::Kick {
                    leg,
                    start,
                    duration: span,
                } => {
                    let part_name = match leg {
                        Leg::Left => "leg_l",
                        Leg::Right => "leg_r",
                    };
                    if let Some(part) = parts.iter_mut().find(|part| part.0 == part_name) {
                        part.6
                            .entry("rotation_degrees")
                            .or_insert_with(|| {
                                vec![
                                    Keyframe::linear(0, 0.0),
                                    Keyframe::linear(film_duration, 0.0),
                                ]
                            })
                            .extend([
                                Keyframe::new(start, 0.0),
                                Keyframe::new(start + span / 2, 60.0),
                                Keyframe::new(start + span, 0.0),
                            ]);
                    }
                }
                Action::Fall {
                    start,
                    duration: span,
                } => {
                    for part in &mut parts {
                        let base_y = part.2;
                        part.6
                            .entry("y")
                            .or_insert_with(|| {
                                vec![
                                    Keyframe::linear(0, base_y),
                                    Keyframe::linear(film_duration, base_y),
                                ]
                            })
                            .extend([
                                Keyframe::new(start, base_y),
                                Keyframe::new(start + span, base_y + s(95.0)),
                                Keyframe::new(film_duration, base_y + s(95.0)),
                            ]);
                        part.6
                            .entry("opacity")
                            .or_insert_with(|| {
                                vec![
                                    Keyframe::linear(0, 1.0),
                                    Keyframe::linear(film_duration, 1.0),
                                ]
                            })
                            .extend([
                                Keyframe::new(start, 1.0),
                                Keyframe::new(start + span, 0.25),
                                Keyframe::new(film_duration, 0.25),
                            ]);
                    }
                }
                Action::Pose {
                    pose,
                    start,
                    duration: span,
                } => {
                    let targets = [
                        ("head", pose.head),
                        ("torso", pose.torso),
                        ("arm_l", pose.arm_l),
                        ("arm_r", pose.arm_r),
                        ("leg_l", pose.leg_l),
                        ("leg_r", pose.leg_r),
                    ];
                    for (name, angle) in targets {
                        if let Some(part) = parts.iter_mut().find(|part| part.0 == name) {
                            part.6
                                .entry("rotation_degrees")
                                .or_insert_with(|| {
                                    vec![
                                        Keyframe::linear(0, 0.0),
                                        Keyframe::linear(film_duration, 0.0),
                                    ]
                                })
                                .extend([
                                    Keyframe::new(start, 0.0),
                                    Keyframe::new(start + span, angle),
                                    Keyframe::new(film_duration, angle),
                                ]);
                        }
                    }
                }
                Action::Crouch {
                    start,
                    duration: span,
                } => {
                    for part in &mut parts {
                        let base_y = part.2;
                        part.6
                            .entry("y")
                            .or_insert_with(|| {
                                vec![
                                    Keyframe::linear(0, base_y),
                                    Keyframe::linear(film_duration, base_y),
                                ]
                            })
                            .extend([
                                Keyframe::new(start, base_y),
                                Keyframe::new(start + span, base_y + s(48.0)),
                                Keyframe::new(film_duration, base_y + s(48.0)),
                            ]);
                    }
                }
                Action::Jump {
                    start,
                    duration: span,
                } => {
                    for part in &mut parts {
                        let base_y = part.2;
                        part.6
                            .entry("y")
                            .or_insert_with(|| {
                                vec![
                                    Keyframe::linear(0, base_y),
                                    Keyframe::linear(film_duration, base_y),
                                ]
                            })
                            .extend([
                                Keyframe::new(start, base_y),
                                Keyframe::new(start + span / 2, base_y - s(150.0)),
                                Keyframe::new(start + span, base_y),
                            ]);
                    }
                }
                Action::Hit {
                    start,
                    duration: span,
                } => {
                    for name in ["torso", "head"] {
                        if let Some(part) = parts.iter_mut().find(|part| part.0 == name) {
                            part.6
                                .entry("rotation_degrees")
                                .or_insert_with(|| {
                                    vec![
                                        Keyframe::linear(0, 0.0),
                                        Keyframe::linear(film_duration, 0.0),
                                    ]
                                })
                                .extend([
                                    Keyframe::new(start, 0.0),
                                    Keyframe::new(start + span / 2, 16.0),
                                    Keyframe::new(start + span, 0.0),
                                ]);
                        }
                    }
                }
            }
        }
        let mut layers = Vec::new();
        for (name, _, _, width, height, color, tracks) in parts {
            let mut layer = Layer::rect(
                format!("{}-{}", self.id, name),
                self.x,
                self.y,
                width,
                height,
                color,
            )
            .frames(0, film_duration);
            for (property, keys) in tracks {
                let mut by_frame = BTreeMap::new();
                for key in keys {
                    let frame = key.frame.min(film_duration);
                    by_frame.insert(frame, Keyframe { frame, ..key });
                }
                let keys: Vec<_> = by_frame.into_values().collect();
                layer = layer.animate(Animation::new(property, keys));
            }
            layers.push(layer);
        }
        for (index, flash) in self.flashes.iter().enumerate() {
            let x = self.x + s(if self.weapon { 96.0 } else { 51.0 });
            let y = self.y + s(if self.weapon { -190.0 } else { -200.0 });
            let mut layer = Layer::circle(
                format!("{}-flash-{index}", self.id),
                x,
                y,
                s(20.0),
                Color::hex("#ffe08a"),
            )
            .frames(0, film_duration)
            .opacity(0.0)
            .animate(Animation::linear(
                "opacity",
                [
                    (0, 0.0),
                    (flash.start, 0.0),
                    (flash.start + flash.duration / 3, 0.95),
                    (flash.start + flash.duration, 0.0),
                    (film_duration, 0.0),
                ],
            ));
            layer.id = format!("{}-flash-{index}", self.id);
            layers.push(layer);
        }
        layers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film() -> Film {
        Film::new(1920, 1080, 60, 1800)
            .name("compose test")
            .font(Font::new(
                "sans",
                "assets/NotoSans-Regular.ttf",
                "Noto Sans",
            ))
            .add(
                Layer::rect("wall", 0.0, 0.0, 1920.0, 1080.0, Color::hex("#111827"))
                    .animate(Animation::linear("opacity", [(0, 1.0), (1800, 1.0)])),
            )
            .actor(
                Actor::new("hero", 420.0, 900.0)
                    .walk_to(620.0, 30, 60)
                    .punch(Arm::Right, 120, 30)
                    .shoot(400, 20)
                    .kick(Leg::Left, 500, 30),
            )
            .actor(Actor::new("enemy", 1480.0, 900.0).fall(760, 50))
    }

    #[test]
    fn compiles_code_first_scene_at_current_schema() {
        let json = film().compile().unwrap();
        let bytes = serde_json::to_vec(&json).unwrap();
        let scene = rve_scene::parse_scene_bytes(&bytes).unwrap();
        // Ordinary films use the same current format as nested zooms.
        assert_eq!(scene.schema_version, rve_scene::SCHEMA_VERSION);
        assert_eq!(scene.layers.len(), 18);
    }

    #[test]
    fn sequences_shift_layers_and_keyframes() {
        let a = Film::new(640, 360, 30, 30)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(
                Layer::rect("a", 0.0, 0.0, 10.0, 10.0, Color::rgb(1.0, 1.0, 1.0))
                    .animate(Animation::linear("x", [(0, 0.0), (30, 40.0)])),
            );
        let b = Film::new(640, 360, 30, 20)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(Layer::rect(
                "b",
                0.0,
                0.0,
                10.0,
                10.0,
                Color::rgb(1.0, 1.0, 1.0),
            ));
        let sequence = Film::sequence([a, b]).unwrap();
        assert_eq!(sequence.duration_frames, 50);
        let json = sequence.compile().unwrap();
        assert_eq!(json["layers"][0]["start_frame"], 0);
        assert_eq!(
            json["compositions"][0]["layers"][0]["animations"][0]["keyframes"][1]["frame"],
            30
        );
        assert_eq!(json["layers"][1]["start_frame"], 30);
        assert_eq!(json["layers"][1]["end_frame"], 50);
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
    }

    #[test]
    fn camera_and_depth_validate() {
        let json = Film::new(1280, 720, 60, 120)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .camera(
                Camera::new(1280.0, 720.0)
                    .animate(Animation::linear("x", [(0, 640.0), (120, 720.0)])),
            )
            .add(Layer::circle("dot", 640.0, 360.0, 20.0, Color::rgb(1.0, 0.5, 0.2)).depth(0.0))
            .compile()
            .unwrap();
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
        assert_eq!(json["camera"]["projection"]["focal_length_px"], 1280.0);
        assert_eq!(json["layers"][0]["depth"]["z"], 0.0);
    }

    #[test]
    fn parallel_overlays_films_at_zero() {
        let a = Film::new(640, 360, 30, 30)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(Layer::rect(
                "a",
                0.0,
                0.0,
                10.0,
                10.0,
                Color::rgb(1.0, 1.0, 1.0),
            ));
        let b = Film::new(640, 360, 30, 20)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(Layer::rect(
                "b",
                20.0,
                20.0,
                10.0,
                10.0,
                Color::rgb(1.0, 1.0, 1.0),
            ));
        let parallel = Film::parallel([a, b]).unwrap();
        assert_eq!(parallel.duration_frames, 30);
        let json = parallel.compile().unwrap();
        assert_eq!(json["layers"][0]["start_frame"], 0);
        assert_eq!(json["layers"][1]["start_frame"], 0);
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
    }

    #[test]
    fn effects_compile_to_scene_effects() {
        let json = Film::new(640, 360, 30, 30)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(
                Layer::text(
                    "glow",
                    "GLOW",
                    20.0,
                    20.0,
                    40.0,
                    Color::hex("#ffffff"),
                    "sans",
                )
                .effect(Effect::bloom(0.4, 0.2, 7.0, 0.55))
                .effect(Effect::drop_shadow(
                    [0.0, 9.0],
                    5.0,
                    Color::hex("#000000"),
                )),
            )
            .compile()
            .unwrap();
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
        assert_eq!(json["layers"][0]["effects"][0]["type"], "bloom");
    }

    #[test]
    fn gradient_and_light_leak_validate() {
        let json = Film::new(640, 360, 30, 30)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(
                Layer::circle("leak", 320.0, 180.0, 180.0, Color::hex("#ffffff"))
                    .gradient(Gradient::radial(
                        [320.0, 180.0],
                        180.0,
                        vec![
                            GradientStop {
                                offset: 0.0,
                                color: Color::rgba(1.0, 0.75, 0.35, 0.8),
                            },
                            GradientStop {
                                offset: 1.0,
                                color: Color::rgba(1.0, 0.4, 0.1, 0.0),
                            },
                        ],
                    ))
                    .effect(Effect::bloom(0.4, 0.2, 7.0, 0.55)),
            )
            .compile()
            .unwrap();
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
    }

    #[test]
    fn light_leak_and_vignette_compile() {
        let json = Film::new(640, 360, 30, 60)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .light_leak("leak", [400.0, 120.0], 160.0, 0, 60, Color::hex("#ffb76b"))
            .vignette("vignette", 0.45)
            .compile()
            .unwrap();
        assert_eq!(json["layers"].as_array().unwrap().len(), 2);
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
    }

    #[test]
    fn armed_actor_actions_compile() {
        let json = Film::new(640, 360, 30, 90)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .actor(
                Actor::new("hero", 200.0, 320.0)
                    .armed()
                    .crouch(10, 15)
                    .jump(30, 20)
                    .hit(60, 15)
                    .shoot(75, 10),
            )
            .compile()
            .unwrap();
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
        assert!(
            json["layers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|layer| layer["id"] == "hero-weapon")
        );
    }

    #[test]
    fn audio_envelope_drives_scale_track() {
        let path =
            std::env::temp_dir().join(format!("rve-compose-envelope-{}.wav", std::process::id()));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for index in 0..48_000 {
            let value = if index % 12_000 < 6_000 { 12_000 } else { 0 };
            writer.write_sample(value).unwrap();
        }
        writer.finalize().unwrap();
        let envelope = AudioEnvelope::from_wav(&path, 30, 1, 30).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(envelope.rms.len(), 30);
        assert!(envelope.peak() > 0.2);
        assert!(!envelope.beats(0.2).is_empty());
        assert_eq!(envelope.scale_track(1.0, 1.3).property, "scale");
    }

    #[test]
    fn envelope_scale_compiles_as_two_valid_tracks() {
        let envelope = AudioEnvelope {
            fps_numerator: 30,
            fps_denominator: 1,
            duration_frames: 3,
            rms: vec![0.2, 0.8, 0.4],
        };
        let scene = Film::new(64, 64, 30, 3)
            .add(
                Layer::rect("pulse", 10.0, 10.0, 20.0, 20.0, Color::hex("#ffffff"))
                    .animate(envelope.scale_track(1.0, 2.0)),
            )
            .compile()
            .unwrap();
        let tracks = scene["layers"][0]["animations"].as_array().unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0]["property"], "scale_x");
        assert_eq!(tracks[1]["property"], "scale_y");
        assert_eq!(tracks[0]["keyframes"], tracks[1]["keyframes"]);
        assert_eq!(tracks[0]["keyframes"].as_array().unwrap().len(), 3);
        rve_scene::parse_scene_bytes(&serde_json::to_vec(&scene).unwrap()).unwrap();

        // Explicit scale tracks must still be checked for collisions.
        let conflict = Film::new(64, 64, 30, 3).add(
            Layer::rect("pulse", 0.0, 0.0, 20.0, 20.0, Color::hex("#ffffff"))
                .animate(envelope.scale_track(1.0, 2.0))
                .animate(Animation::linear("scale_x", [(0, 1.0), (2, 2.0)])),
        );
        assert!(
            conflict
                .compile()
                .unwrap_err()
                .contains("duplicate `scale_x`")
        );
    }

    #[test]
    fn light_leak_and_nested_zoom_use_local_centers() {
        let leak = Film::new(320, 180, 30, 30)
            .light_leak("leak", [100.0, 80.0], 60.0, 0, 29, Color::hex("#ff5522"))
            .compile()
            .unwrap();
        assert_eq!(leak["layers"][0]["gradient"]["center"], json!([0.0, 0.0]));
        rve_scene::parse_scene_bytes(&serde_json::to_vec(&leak).unwrap()).unwrap();
        for transition in [Transition::Zoom, Transition::ZoomOut] {
            let film = || Film::new(320, 180, 30, 30);
            let zoom = Film::transition(film(), film(), transition, 20).unwrap();
            let scene = Film::sequence(vec![film(), zoom])
                .unwrap()
                .compile()
                .unwrap();
            assert_eq!(scene["schema_version"], rve_scene::SCHEMA_VERSION);
            let nested = scene["compositions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|composition| {
                    composition["layers"].as_array().is_some_and(|layers| {
                        layers
                            .iter()
                            .any(|layer| layer["transform"]["anchor"] == json!([160.0, 90.0]))
                    })
                })
                .unwrap();
            assert!(
                nested["layers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|layer| layer["transform"]["anchor"] == json!([160.0, 90.0]))
            );
            rve_scene::parse_scene_bytes(&serde_json::to_vec(&scene).unwrap()).unwrap();
        }
    }

    #[test]
    fn layer_mask_compiles_and_validates() {
        let json = Film::new(640, 360, 30, 30)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(
                Layer::rect("masked", 0.0, 0.0, 640.0, 360.0, Color::hex("#ffffff")).mask(
                    Mask::rect(640.0, 360.0)
                        .animate(Animation::linear("scale_x", [(0, 0.0), (30, 1.0)])),
                ),
            )
            .compile()
            .unwrap();
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
        assert_eq!(
            json["layers"][0]["mask"]["animations"][0]["property"],
            "scale_x"
        );
    }

    #[test]
    fn crossfade_extends_duration_and_fades_incoming_group() {
        let a = Film::new(640, 360, 30, 30)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(Layer::rect(
                "a",
                0.0,
                0.0,
                10.0,
                10.0,
                Color::rgb(1.0, 1.0, 1.0),
            ));
        let b = Film::new(640, 360, 30, 40)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(Layer::rect(
                "b",
                20.0,
                20.0,
                10.0,
                10.0,
                Color::rgb(1.0, 1.0, 1.0),
            ));
        let json = Film::crossfade(a, b, 10).unwrap().compile().unwrap();
        assert_eq!(json["duration_frames"], 60);
        assert_eq!(json["layers"][1]["start_frame"], 20);
        assert_eq!(json["layers"][1]["animations"][0]["property"], "opacity");
        let bytes = serde_json::to_vec(&json).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
    }

    #[test]
    fn slide_and_zoom_transitions_emit_transform_tracks() {
        let make = |name: &str, duration: u32| {
            Film::new(640, 360, 30, duration)
                .font(Font::new("sans", "font.ttf", "Noto Sans"))
                .add(Layer::rect(
                    name,
                    10.0,
                    10.0,
                    20.0,
                    20.0,
                    Color::rgb(1.0, 1.0, 1.0),
                ))
        };
        let slide = Film::transition(make("a", 30), make("b", 30), Transition::SlideLeft, 10)
            .unwrap()
            .compile()
            .unwrap();
        assert!(
            slide["layers"][0]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "x")
        );
        let bytes = serde_json::to_vec(&slide).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();

        let wipe = Film::transition(make("c1", 30), make("d1", 30), Transition::WipeLeft, 10)
            .unwrap()
            .compile()
            .unwrap();
        assert!(
            wipe["layers"][1]["mask"]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "x")
        );
        let bytes = serde_json::to_vec(&wipe).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();

        let wipe_right =
            Film::transition(make("c2", 30), make("d2", 30), Transition::WipeRight, 10)
                .unwrap()
                .compile()
                .unwrap();
        assert!(
            wipe_right["layers"][1]["mask"]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "x")
        );
        let bytes = serde_json::to_vec(&wipe_right).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();

        let zoom = Film::transition(make("c", 30), make("d", 30), Transition::Zoom, 10)
            .unwrap()
            .compile()
            .unwrap();
        assert!(
            zoom["layers"][0]["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "scale_x")
        );
        let bytes = serde_json::to_vec(&zoom).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();

        let zoom_out = Film::transition(make("e", 30), make("f", 30), Transition::ZoomOut, 10)
            .unwrap()
            .compile()
            .unwrap();
        let grow = zoom_out["layers"][0]["animations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|track| track["property"] == "scale_x")
            .unwrap();
        assert_eq!(
            grow["keyframes"].as_array().unwrap().last().unwrap()["value"],
            1.18
        );
        let bytes = serde_json::to_vec(&zoom_out).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();

        let iris = Film::transition(make("g", 30), make("h", 30), Transition::Iris, 10)
            .unwrap()
            .compile()
            .unwrap();
        let mask = &iris["layers"][1]["mask"];
        assert_eq!(mask["content"]["type"], "circle");
        assert_eq!(mask["transform"]["x"], 320.0);
        // The full-size circle must reach the frame corners.
        assert!(mask["content"]["radius"].as_f64().unwrap() >= 320.0_f64.hypot(180.0));
        assert!(
            mask["animations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|track| track["property"] == "scale_y")
        );
        let bytes = serde_json::to_vec(&iris).unwrap();
        rve_scene::parse_scene_bytes(&bytes).unwrap();
    }

    #[test]
    fn rejects_duplicate_layer_ids() {
        let error = Film::new(640, 360, 30, 90)
            .font(Font::new("sans", "font.ttf", "Noto Sans"))
            .add(Layer::rect(
                "same",
                0.0,
                0.0,
                10.0,
                10.0,
                Color::rgb(1.0, 1.0, 1.0),
            ))
            .add(Layer::rect(
                "same",
                0.0,
                0.0,
                10.0,
                10.0,
                Color::rgb(1.0, 1.0, 1.0),
            ))
            .compile()
            .unwrap_err();
        assert!(error.contains("duplicate layer id"), "{error}");
    }
}
