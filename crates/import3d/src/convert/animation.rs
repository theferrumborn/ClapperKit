//! Bounded glTF animation sampling in the original node-local TRS space.
use super::{ConvertLimits, Res, bad, floats, over, unsup};
use gltf::accessor::Dimensions;
use gltf::animation::{Interpolation, Property};
use rve_scene::scene3d::Transform3d;
use std::collections::BTreeMap;

const MAX_CHANNELS: usize = 4096;
const MAX_EXACT_FRAME: u64 = 1 << 53;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Translation,
    Rotation,
    Scale,
}

#[derive(Debug, Clone)]
enum Values {
    Vector(Vec<[f32; 3]>),
    Rotation(Vec<[f32; 4]>),
}

#[derive(Debug, Clone)]
struct Channel {
    times: Vec<f64>,
    interpolation: Interpolation,
    values: Values,
}

/// One selected glTF animation. Channel data and work are bounded at admission.
#[derive(Debug, Clone)]
pub(super) struct NodeAnimation {
    channels: BTreeMap<(usize, Target), Channel>,
    duration_seconds: f64,
}

impl NodeAnimation {
    pub(super) fn read(
        document: &gltf::Document,
        buffers: &[Vec<u8>],
        selected_index: usize,
        limits: &ConvertLimits,
    ) -> Res<Self> {
        let animation = document
            .animations()
            .nth(selected_index)
            .ok_or_else(|| bad(format!("animation {selected_index} does not exist")))?;
        let max_channels = limits.max_nodes.saturating_mul(3).min(MAX_CHANNELS);
        if animation.channels().nth(max_channels).is_some() {
            return Err(over(format!("animation channels exceed {max_channels}")));
        }
        // Never widen the established native animation admission ceiling.
        let max_keys = limits
            .source
            .max_animation_keys
            .min(rve_scene::scene3d::SourceLimits3d::default().max_animation_keys);
        let mut total_keys = 0_u64;
        let mut channels = BTreeMap::new();
        let mut duration_seconds: f64 = 0.0;
        for channel in animation.channels() {
            let target = channel.target();
            let node = target.node();
            let node_index = node.index();
            if node_index >= limits.max_nodes {
                return Err(over("animation targets a node outside the node limit"));
            }
            // Animated matrices cannot be updated as separate TRS channels without decomposition.
            if matches!(node.transform(), gltf::scene::Transform::Matrix { .. }) {
                return Err(unsup(format!(
                    "animated node {node_index} uses a matrix transform"
                )));
            }
            let property = match target.property() {
                Property::Translation => Target::Translation,
                Property::Rotation => Target::Rotation,
                Property::Scale => Target::Scale,
                Property::MorphTargetWeights => {
                    return Err(unsup("animated morph weights are unsupported"));
                }
            };
            let sampler = channel.sampler();
            let input = sampler.input();
            let count =
                u64::try_from(input.count()).map_err(|_| over("animation key count overflow"))?;
            total_keys = total_keys
                .checked_add(count)
                .filter(|count| *count <= max_keys)
                .ok_or_else(|| over(format!("animation keys exceed {max_keys}")))?;
            let times: Vec<f64> = floats::<1>(buffers, &input, Dimensions::Scalar, max_keys)?
                .into_iter()
                .map(|value| f64::from(value[0]))
                .collect();
            if times.is_empty() || times[0] < 0.0 || times.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err(bad(
                    "animation input times must be nonnegative and strictly increasing",
                ));
            }
            duration_seconds =
                duration_seconds.max(*times.last().ok_or_else(|| bad("empty animation times"))?);
            let interpolation = sampler.interpolation();
            let multiplier = if interpolation == Interpolation::CubicSpline {
                3
            } else {
                1
            };
            let expected = times
                .len()
                .checked_mul(multiplier)
                .ok_or_else(|| over("animation output count overflow"))?;
            let output = sampler.output();
            if output.count() != expected {
                return Err(bad(
                    "animation sampler output count does not match its input",
                ));
            }
            let output_limit = max_keys
                .checked_mul(3)
                .ok_or_else(|| over("animation output limit overflow"))?;
            let values = match property {
                Target::Translation | Target::Scale => Values::Vector(floats::<3>(
                    buffers,
                    &output,
                    Dimensions::Vec3,
                    output_limit,
                )?),
                Target::Rotation => {
                    let values = floats::<4>(buffers, &output, Dimensions::Vec4, output_limit)?;
                    for index in 0..times.len() {
                        let key = if multiplier == 3 {
                            3 * index + 1
                        } else {
                            index
                        };
                        let length = values[key]
                            .iter()
                            .map(|value| f64::from(*value).powi(2))
                            .sum::<f64>()
                            .sqrt();
                        // glTF rotation keys are unit quaternions; small f32 storage error is admitted.
                        if !length.is_finite() || (length - 1.0).abs() > 1e-4 {
                            return Err(bad("animation rotation key must be a unit quaternion"));
                        }
                    }
                    Values::Rotation(values)
                }
            };
            if channels
                .insert(
                    (node_index, property),
                    Channel {
                        times,
                        interpolation,
                        values,
                    },
                )
                .is_some()
            {
                return Err(bad(format!(
                    "duplicate animation channel on node {node_index}"
                )));
            }
        }
        if channels.is_empty() {
            return Err(bad("animation contains no channels"));
        }
        Ok(Self {
            channels,
            duration_seconds,
        })
    }

    pub(super) fn duration_seconds(&self) -> f64 {
        self.duration_seconds
    }

    /// Present channels in translation, rotation, scale order.
    pub(super) fn channels(&self, node: usize) -> [bool; 3] {
        [
            self.channels.contains_key(&(node, Target::Translation)),
            self.channels.contains_key(&(node, Target::Rotation)),
            self.channels.contains_key(&(node, Target::Scale)),
        ]
    }

    // Local joint channels can preserve STEP independently of other TRS channels.
    pub(super) fn step_channels(&self, node: usize) -> [bool; 3] {
        [Target::Translation, Target::Rotation, Target::Scale].map(|target| {
            self.channels
                .get(&(node, target))
                .is_some_and(|channel| channel.interpolation == Interpolation::Step)
        })
    }

    // A hierarchy can hold between samples only if every varying source channel
    // is STEP. Constant linear/cubic channels do not introduce motion.
    pub(super) fn step_or_constant(&self, node: usize) -> bool {
        self.channels
            .range((node, Target::Translation)..=(node, Target::Scale))
            .all(|(_, channel)| {
                channel.interpolation == Interpolation::Step || channel.is_constant()
            })
    }

    pub(super) fn nodes(&self) -> impl Iterator<Item = usize> + '_ {
        let mut last = None;
        self.channels.keys().filter_map(move |&(node, _)| {
            if last == Some(node) {
                None
            } else {
                last = Some(node);
                Some(node)
            }
        })
    }

    /// Convert a rational frame timestamp to seconds without cumulative stepping drift.
    pub(super) fn sample_frame(
        &self,
        node: usize,
        frame: u64,
        fps_num: u32,
        fps_den: u32,
        base: Transform3d,
    ) -> Res<Transform3d> {
        if fps_num == 0 || fps_den == 0 || frame > MAX_EXACT_FRAME {
            return Err(bad(
                "animation frame or frame rate is outside the supported clock",
            ));
        }
        self.sample(
            node,
            frame as f64 * f64::from(fps_den) / f64::from(fps_num),
            base,
        )
    }

    /// Clamp outside each channel's key range and preserve unanimated local components.
    pub(super) fn sample(
        &self,
        node: usize,
        seconds: f64,
        mut base: Transform3d,
    ) -> Res<Transform3d> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(bad("animation sample time must be finite and nonnegative"));
        }
        for (&(node_index, target), channel) in self
            .channels
            .range((node, Target::Translation)..=(node, Target::Scale))
        {
            debug_assert_eq!(node_index, node);
            let (left, right, t, delta) = channel.interval(seconds);
            match (&channel.values, target) {
                (Values::Vector(values), Target::Translation | Target::Scale) => {
                    let sampled = vector(values, channel.interpolation, left, right, t, delta);
                    if !sampled.iter().all(|v| v.is_finite()) {
                        return Err(bad("animation produced nonfinite vector"));
                    }
                    if target == Target::Translation {
                        base.translation = sampled;
                    } else {
                        base.scale = sampled;
                    }
                }
                (Values::Rotation(values), Target::Rotation) => {
                    base.rotation_xyzw =
                        rotation(values, channel.interpolation, left, right, t, delta)?;
                }
                _ => return Err(bad("invalid animation channel representation")),
            }
        }
        Ok(base)
    }
}

impl Channel {
    fn is_constant(&self) -> bool {
        fn constant<const N: usize>(values: &[[f32; N]], cubic: bool) -> bool {
            if cubic {
                let Some(first) = values.get(1) else {
                    return false;
                };
                values.chunks_exact(3).all(|key| {
                    key[1] == *first
                        && key[0].iter().all(|value| *value == 0.0)
                        && key[2].iter().all(|value| *value == 0.0)
                })
            } else {
                values
                    .first()
                    .is_some_and(|first| values.iter().all(|value| value == first))
            }
        }
        let cubic = self.interpolation == Interpolation::CubicSpline;
        match &self.values {
            Values::Vector(values) => constant(values, cubic),
            Values::Rotation(values) => constant(values, cubic),
        }
    }

    fn interval(&self, seconds: f64) -> (usize, usize, f64, f64) {
        let next = self.times.partition_point(|time| *time <= seconds);
        if next == 0 {
            return (0, 0, 0.0, 0.0);
        }
        if next == self.times.len() {
            let last = next - 1;
            return (last, last, 0.0, 0.0);
        }
        let left = next - 1;
        let delta = self.times[next] - self.times[left];
        (left, next, (seconds - self.times[left]) / delta, delta)
    }
}

fn hermite(a: f64, out: f64, b: f64, incoming: f64, t: f64, duration: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    (2.0 * t3 - 3.0 * t2 + 1.0) * a
        + (t3 - 2.0 * t2 + t) * duration * out
        + (-2.0 * t3 + 3.0 * t2) * b
        + (t3 - t2) * duration * incoming
}

fn sample_values<const N: usize>(
    values: &[[f32; N]],
    mode: Interpolation,
    left: usize,
    right: usize,
    t: f64,
    duration: f64,
) -> [f64; N] {
    let index = |key| {
        if mode == Interpolation::CubicSpline {
            key * 3 + 1
        } else {
            key
        }
    };
    let a = values[index(left)].map(f64::from);
    if left == right || mode == Interpolation::Step {
        return a;
    }
    let b = values[index(right)].map(f64::from);
    match mode {
        Interpolation::Linear => std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t),
        Interpolation::CubicSpline => std::array::from_fn(|i| {
            hermite(
                a[i],
                f64::from(values[left * 3 + 2][i]),
                b[i],
                f64::from(values[right * 3][i]),
                t,
                duration,
            )
        }),
        Interpolation::Step => a,
    }
}

fn vector(
    values: &[[f32; 3]],
    mode: Interpolation,
    left: usize,
    right: usize,
    t: f64,
    duration: f64,
) -> [f64; 3] {
    sample_values(values, mode, left, right, t, duration)
}

fn normalized(q: [f64; 4]) -> Res<[f64; 4]> {
    let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !norm.is_finite() || norm <= f64::MIN_POSITIVE {
        return Err(bad("animation produced an invalid quaternion"));
    }
    Ok(q.map(|v| v / norm))
}

fn rotation(
    values: &[[f32; 4]],
    mode: Interpolation,
    left: usize,
    right: usize,
    t: f64,
    duration: f64,
) -> Res<[f64; 4]> {
    if mode != Interpolation::Linear || left == right {
        // Cubic rotations normalize the Hermite result without flipping tangent signs.
        return normalized(sample_values(values, mode, left, right, t, duration));
    }
    let a = normalized(values[left].map(f64::from))?;
    let mut b = normalized(values[right].map(f64::from))?;
    let mut dot = a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    if dot < 0.0 {
        b = b.map(|v| -v);
        dot = -dot;
    }
    let dot = dot.clamp(0.0, 1.0);
    let output = if dot > 1.0 - 8.0 * f64::EPSILON {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    } else {
        let angle = dot.acos();
        let divisor = angle.sin();
        let from = ((1.0 - t) * angle).sin() / divisor;
        let to = (t * angle).sin() / divisor;
        std::array::from_fn(|i| from * a[i] + to * b[i])
    };
    normalized(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_policy_distinguishes_local_channels_and_mixed_hierarchies() {
        let translation = Channel {
            times: vec![0.0, 0.05],
            interpolation: Interpolation::Step,
            values: Values::Vector(vec![[0.0; 3], [4.0, 0.0, 0.0]]),
        };
        let rotation = Channel {
            times: vec![0.0, 0.05],
            interpolation: Interpolation::Step,
            values: Values::Rotation(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.0]]),
        };
        let mut channels = BTreeMap::new();
        channels.insert((0, Target::Translation), translation);
        channels.insert((0, Target::Rotation), rotation);
        let mut animation = NodeAnimation {
            channels,
            duration_seconds: 0.05,
        };
        assert_eq!(animation.step_channels(0), [true, true, false]);
        assert!(animation.step_or_constant(0));
        let base = Transform3d {
            translation: [0.0; 3],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        };
        let samples: Vec<_> = (0..3)
            .map(|frame| animation.sample_frame(0, frame, 30000, 1001, base).unwrap())
            .collect();
        let mut count = 0;
        let tracks = super::super::sample_tracks(
            &samples,
            [true; 3],
            animation.step_channels(0),
            base,
            &mut count,
            4096,
        )
        .unwrap();
        let x = &tracks.translation[0].keyframes;
        assert_eq!(x[0].easing, rve_scene::Easing::Step);
        assert_eq!(x[1].value, 0.0);
        assert_eq!(x[2].value, 4.0);
        assert!(
            tracks
                .rotation
                .iter()
                .all(|key| key.easing == rve_scene::Easing::Step)
        );
        // An off-grid STEP at 0.05 seconds falls between frames 1 and 2;
        // integer sampling necessarily delays the native jump to frame 2.
        let scalar = rve_scene::Track {
            property: rve_scene::Property::X,
            keyframes: x.clone(),
        };
        assert_eq!(
            scalar.evaluate_sample(rve_scene::FrameSample::new(1, 1, 2).unwrap()),
            0.0
        );
        assert_eq!(scalar.evaluate(2), 4.0);

        animation.channels.insert(
            (0, Target::Scale),
            Channel {
                times: vec![0.0, 0.05],
                interpolation: Interpolation::Linear,
                values: Values::Vector(vec![[1.0; 3], [2.0; 3]]),
            },
        );
        assert!(!animation.step_or_constant(0));
        assert_eq!(animation.step_channels(0), [true, true, false]);
        animation
            .channels
            .get_mut(&(0, Target::Scale))
            .unwrap()
            .values = Values::Vector(vec![[1.0; 3], [1.0; 3]]);
        assert!(animation.step_or_constant(0));
        // Equal cubic values are still varying when a tangent is nonzero.
        let channel = animation.channels.get_mut(&(0, Target::Scale)).unwrap();
        channel.interpolation = Interpolation::CubicSpline;
        channel.values = Values::Vector(vec![
            [0.0; 3],
            [1.0; 3],
            [1.0, 0.0, 0.0],
            [0.0; 3],
            [1.0; 3],
            [0.0; 3],
        ]);
        assert!(!animation.step_or_constant(0));
    }

    #[test]
    fn loaded_channel_uses_rational_frame_clock_and_preserves_other_axes() {
        let document = serde_json::json!({
            "asset":{"version":"2.0"},
            "buffers":[{"byteLength":32}],
            "bufferViews":[
                {"buffer":0,"byteOffset":0,"byteLength":8},
                {"buffer":0,"byteOffset":8,"byteLength":24}
            ],
            "accessors":[
                {"bufferView":0,"componentType":5126,"count":2,"type":"SCALAR",
                 "min":[0],"max":[1]},
                {"bufferView":1,"componentType":5126,"count":2,"type":"VEC3"}
            ],
            "nodes":[{}],
            "animations":[{"samplers":[{"input":0,"output":1,"interpolation":"LINEAR"}],
                "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}]}]
        });
        let gltf = gltf::Gltf::from_slice(&serde_json::to_vec(&document).unwrap()).unwrap();
        let bytes: Vec<u8> = [0.0_f32, 1.0, 0.0, 0.0, 0.0, 10.0, 2.0, 4.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let animation =
            NodeAnimation::read(&gltf.document, &[bytes], 0, &ConvertLimits::default()).unwrap();
        let base = Transform3d {
            translation: [3.0, 3.0, 3.0],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            scale: [2.0, 3.0, 4.0],
        };
        assert_eq!(animation.channels(0), [true, false, false]);
        let sampled = animation.sample_frame(0, 15, 30, 1, base).unwrap();
        assert_eq!(sampled.translation, [5.0, 1.0, 2.0]);
        assert_eq!(sampled.rotation_xyzw, base.rotation_xyzw);
        assert_eq!(sampled.scale, base.scale);
        assert!(animation.sample(0, f64::NAN, base).is_err());
    }

    #[test]
    fn translation_linear_step_and_scaled_hermite() {
        let pair = [[0.0, 2.0, 4.0], [10.0, 6.0, 8.0]];
        assert_eq!(
            vector(&pair, Interpolation::Step, 0, 1, 0.5, 2.0),
            [0.0, 2.0, 4.0]
        );
        assert_eq!(
            vector(&pair, Interpolation::Linear, 0, 1, 0.5, 2.0),
            [5.0, 4.0, 6.0]
        );
        let cubic = [
            [0.0; 3],
            [0.0; 3],
            [2.0, 0.0, 0.0],
            [0.0; 3],
            [2.0, 0.0, 0.0],
            [0.0; 3],
        ];
        assert_eq!(
            vector(&cubic, Interpolation::CubicSpline, 0, 1, 0.5, 2.0),
            [1.5, 0.0, 0.0]
        );
    }

    #[test]
    fn rotation_slerp_uses_short_arc_and_cubic_normalizes() {
        let end = std::f32::consts::FRAC_1_SQRT_2;
        let q = [[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, -end, -end]];
        let midpoint = rotation(&q, Interpolation::Linear, 0, 1, 0.5, 1.0).unwrap();
        assert!((midpoint[2] - (std::f64::consts::PI / 8.0).sin()).abs() < 1e-7);
        assert!((midpoint[3] - (std::f64::consts::PI / 8.0).cos()).abs() < 1e-7);
        let zero = [0.0; 4];
        let cubic = [zero, q[0], zero, zero, [0.0, 0.0, 1.0, 0.0], zero];
        let midpoint = rotation(&cubic, Interpolation::CubicSpline, 0, 1, 0.5, 1.0).unwrap();
        assert!((midpoint[2] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
        assert!((midpoint[3] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
        let opposite = [zero, q[0], zero, zero, [0.0, 0.0, 0.0, -1.0], zero];
        assert!(rotation(&opposite, Interpolation::CubicSpline, 0, 1, 0.5, 1.0).is_err());
    }
}
