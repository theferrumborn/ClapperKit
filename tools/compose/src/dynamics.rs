//! Deterministic authoring helpers. Simulations are baked into editable native tracks.
use crate::{Color, Layer, ParticleEmitter};
use rve_scene::vector::{PathCommand, VectorPath, VectorShape, VectorSource};
use rve_scene::{Content, Easing, Keyframe, LiquidBlob, LiquidField, LiquidProperty, LiquidTrack};

pub fn burst(
    id: &str,
    origin: [f64; 2],
    count: u32,
    lifetime: u32,
    seed: u64,
    color: Color,
) -> Layer {
    let emitter = ParticleEmitter {
        seed,
        start_frame: 0,
        interval_frames: 1,
        burst_count: count,
        lifetime_frames: lifetime.into(),
        emissions: Some(1),
        origin,
        position_spread: [0.; 2],
        velocity_min: [-3., -6.],
        velocity_max: [3., -2.],
        acceleration: [0., 0.15],
    };
    Layer::native(
        id,
        0.,
        0.,
        Content::Particles {
            emitter,
            radius: 2.,
        },
        color,
    )
}

/// A freely falling layer origin, with frame-locked impacts for sound and acting.
pub struct BounceTrack {
    pub vertical: crate::Animation,
    pub contacts: Vec<(u32, f64)>,
}

impl BounceTrack {
    /// Use the first fall to establish gravity. Quantize each return to a
    /// whole frame, then solve its launch speed so the surface never drifts.
    pub fn falling(
        release: u32,
        first_hit: u32,
        start_y: f64,
        rest_y: f64,
        restitution: f64,
        rebounds: u32,
    ) -> Result<Self, String> {
        let fall = first_hit.saturating_sub(release);
        if !(1..=36000).contains(&fall)
            || rebounds > 32
            || !(0.0..1.0).contains(&restitution)
            || !start_y.is_finite()
            || !rest_y.is_finite()
            || rest_y <= start_y
            || !(rest_y - start_y).is_finite()
        {
            return Err("expected a downward fall of 1..36000 frames, restitution in [0,1) and at most 32 rebounds".into());
        }
        let half_g = (rest_y - start_y) / f64::from(fall).powi(2);
        let mut keys = vec![(0, start_y)];
        if release > 0 {
            keys.push((release, start_y));
        }
        for i in 1..fall {
            keys.push((release + i, start_y + half_g * f64::from(i).powi(2)));
        }
        keys.push((first_hit, rest_y));
        let mut contacts = vec![(first_hit, 1.)];
        let mut at = first_hit;
        let mut flight = 2. * f64::from(fall);
        for _ in 0..rebounds {
            flight *= restitution;
            let span = flight.round() as u32;
            // A one-frame flight cannot show separation, so don't emit a hit.
            if span < 2 {
                break;
            }
            let end = at.checked_add(span).ok_or("bounce frame overflow")?;
            if end - release > 36000 {
                return Err("bounce exceeds 36000 frames".into());
            }
            for i in 1..span {
                keys.push((
                    at + i,
                    rest_y - half_g * (f64::from(i) * f64::from(span - i)),
                ));
            }
            keys.push((end, rest_y));
            contacts.push((end, f64::from(span) / (2. * f64::from(fall))));
            at = end;
        }
        Ok(Self {
            vertical: crate::Animation::linear("y", keys),
            contacts,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Drop {
    pub center: [f64; 2],
    pub velocity: [f64; 2],
    pub radius: f64,
}

pub fn liquid(
    id: &str,
    drops: &[Drop],
    gravity: f64,
    floor: f64,
    frames: u32,
    color: Color,
) -> Result<Layer, String> {
    if !(1..=32).contains(&drops.len())
        || !(1..=1024).contains(&frames)
        || !floor.is_finite()
        || !gravity.is_finite()
    {
        return Err("liquid needs 1..32 drops, 1..1024 frames and finite floor/gravity".into());
    }
    let mut blobs = Vec::new();
    for drop in drops {
        let mut p = drop.center;
        let mut v = drop.velocity;
        if !drop.radius.is_finite()
            || drop.radius <= 0.
            || !p.iter().chain(&v).all(|x| x.is_finite())
            || p[1] + drop.radius > floor
        {
            return Err("invalid drop or center below floor clearance".into());
        }
        let mut tracks = [LiquidProperty::X, LiquidProperty::Y].map(|property| LiquidTrack {
            property,
            keyframes: Vec::new(),
        });
        for frame in 0..frames {
            for (track, value) in tracks.iter_mut().zip(p) {
                track.keyframes.push(Keyframe {
                    frame: frame.into(),
                    value,
                    easing: Easing::Linear,
                });
            }
            v[1] += gravity;
            p[0] += v[0];
            p[1] += v[1];
            if p[1] + drop.radius > floor {
                p[1] = floor - drop.radius;
                v[1] *= -0.4;
                v[0] *= 0.91;
            }
        }
        blobs.push(LiquidBlob {
            center: drop.center,
            radius: drop.radius,
            animations: tracks.into(),
        });
    }
    let field = LiquidField {
        blobs,
        smoothness: 8.,
        soft_edge: 1.,
    };
    Ok(Layer::native(
        id,
        0.,
        0.,
        Content::LiquidField { field },
        color,
    ))
}

// A pinned grid with stretch constraints. Each step advances one authoring frame.
#[derive(Clone, Debug)]
pub struct Cloth {
    columns: usize,
    spacing: f64,
    points: Vec<[f64; 2]>,
    previous: Vec<[f64; 2]>,
}

impl Cloth {
    pub fn pinned(columns: usize, rows: usize, spacing: f64) -> Result<Self, String> {
        if !(2..=64).contains(&columns)
            || !(2..=64).contains(&rows)
            || !spacing.is_finite()
            || spacing <= 0.
        {
            return Err("cloth needs 2..64 points per axis and positive spacing".into());
        }
        let points: Vec<_> = (0..rows * columns)
            .map(|i| {
                [
                    (i % columns) as f64 * spacing,
                    (i / columns) as f64 * spacing,
                ]
            })
            .collect();
        Ok(Self {
            columns,
            spacing,
            previous: points.clone(),
            points,
        })
    }

    pub fn step(&mut self, acceleration: [f64; 2]) -> Result<(), String> {
        if !acceleration.iter().all(|v| v.is_finite()) {
            return Err("nonfinite cloth acceleration".into());
        }
        let mut next = self.points.clone();
        for (i, p) in next.iter_mut().enumerate().skip(self.columns) {
            for k in 0..2 {
                p[k] += 0.985 * (self.points[i][k] - self.previous[i][k]) + acceleration[k];
            }
        }
        for _ in 0..8 {
            for i in self.columns..next.len() {
                for j in [
                    Some(i - self.columns),
                    (!i.is_multiple_of(self.columns)).then_some(i - 1),
                ]
                .into_iter()
                .flatten()
                {
                    let delta = [next[i][0] - next[j][0], next[i][1] - next[j][1]];
                    let length = delta[0].hypot(delta[1]);
                    if length <= f64::EPSILON {
                        continue;
                    }
                    let share = if j < self.columns { 1. } else { 0.5 };
                    for (k, d) in delta.into_iter().enumerate() {
                        let correction = d * (1. - self.spacing / length);
                        next[i][k] -= share * correction;
                        next[j][k] += (1. - share) * correction;
                    }
                }
            }
        }
        if !next.iter().flatten().all(|x| x.is_finite()) {
            return Err("cloth simulation overflow".into());
        }
        self.previous = std::mem::replace(&mut self.points, next);
        Ok(())
    }

    pub fn silhouette(&self, id: &str, origin: [f64; 2], color: Color) -> Layer {
        let w = self.columns;
        let n = self.points.len();
        // Walk the perimeter once so folds do not introduce internal paint seams.
        let indices = (0..w)
            .chain((2 * w - 1..n).step_by(w))
            .chain((n - w..n - 1).rev())
            .chain((w..n - w).step_by(w).rev());
        let mut commands: Vec<_> = indices
            .map(|i| {
                if i == 0 {
                    PathCommand::Move { to: self.points[i] }
                } else {
                    PathCommand::Line { to: self.points[i] }
                }
            })
            .collect();
        commands.push(PathCommand::Close {});
        let source = VectorSource::Inline {
            path: VectorPath {
                commands,
                fill_rule: Default::default(),
            },
        };
        let shape = VectorShape {
            source,
            fill: true,
            stroke: None,
            reveal: None,
            morph: None,
        };
        Layer::native(id, origin[0], origin[1], Content::Vector { shape }, color)
    }
}

/// Bake end-effector targets into a native parent/child pose track.
pub fn limb_rig(
    root: [f64; 2],
    lengths: [f64; 2],
    bend: f64,
    targets: &[(u32, [f64; 2])],
) -> Result<rve_scene::Rig, String> {
    use rve_scene::{Bone, BoneTransform, NamedKeyframe, NamedPose, PoseBone, Rig};
    if targets.is_empty()
        || targets.windows(2).any(|p| p[0].0 >= p[1].0)
        || !bend.is_finite()
        || lengths
            .iter()
            .any(|x| !x.is_finite() || *x < 0.00001 || *x > 1e6)
    {
        return Err(
            "limb requires ordered target frames, finite bend and valid bone lengths".into(),
        );
    }
    let mut rig = Rig::default();
    rig.bones.push(Bone {
        id: "upper".into(),
        parent: None,
        rest: BoneTransform {
            x: root[0],
            y: root[1],
            ..Default::default()
        },
    });
    rig.bones.push(Bone {
        id: "lower".into(),
        parent: Some("upper".into()),
        rest: BoneTransform {
            x: lengths[0],
            ..Default::default()
        },
    });
    let mut previous: Option<f64> = None;
    for &(frame, target) in targets {
        let solution = crate::solve_two_bone_ik(root, target, lengths[0], lengths[1], bend)
            .map_err(|e| e.to_string())?;
        let mut angle = solution.shoulder_degrees;
        if let Some(last) = previous {
            // Unwrap through the signed boundary to avoid a full spin between poses.
            angle = last + (angle - last + 180.0_f64).rem_euclid(360.) - 180.;
        }
        previous = Some(angle);
        let id = format!("reach-{frame}");
        let bones = [("upper", angle), ("lower", solution.elbow_degrees)]
            .into_iter()
            .map(|(bone, rotation_degrees)| PoseBone {
                bone: bone.into(),
                delta: BoneTransform {
                    rotation_degrees,
                    ..Default::default()
                },
            })
            .collect();
        rig.poses.push(NamedPose {
            id: id.clone(),
            bones,
        });
        rig.playback.poses.push(NamedKeyframe {
            frame: frame.into(),
            value: id,
            easing: Easing::Linear,
        });
    }
    Ok(rig)
}

#[derive(Clone, Copy, Debug)]
pub struct BodyKey {
    pub frame: u32,
    pub pelvis: [f64; 2],
    pub wrists: [[f64; 2]; 2],
    pub ankles: [[f64; 2]; 2],
    pub head_degrees: f64,
}

pub fn body_rig(height: f64, keys: &[BodyKey]) -> Result<rve_scene::Rig, String> {
    build_body(height, keys, None)
}

/// Pin an item's local handle to the wrist and set owner-space angles per pose.
pub fn carrying_rig(
    height: f64,
    keys: &[BodyKey],
    arm: crate::Arm,
    handle: [f64; 2],
    degrees: &[f64],
) -> Result<rve_scene::Rig, String> {
    if degrees.len() != keys.len() || !degrees.iter().chain(&handle).all(|v| v.is_finite()) {
        return Err("expected a finite handle and one finite grip angle per body key".into());
    }
    let index = match arm {
        crate::Arm::Left => 0,
        crate::Arm::Right => 1,
    };
    let mut rig = build_body(height, keys, Some((index, degrees)))?;
    // Offset in the rotating hand's local frame, never in screen coordinates.
    rig.bones.push(rve_scene::Bone {
        id: "held-item".into(),
        parent: Some(["left-hand", "right-hand"][index].into()),
        rest: rve_scene::BoneTransform {
            x: -handle[0],
            y: -handle[1],
            ..Default::default()
        },
    });
    Ok(rig)
}

fn build_body(
    height: f64,
    keys: &[BodyKey],
    grip: Option<(usize, &[f64])>,
) -> Result<rve_scene::Rig, String> {
    use rve_scene::{Bone, BoneTransform, NamedKeyframe, NamedPose, PoseBone, Rig};
    if !(1.0..=1e6).contains(&height)
        || !(1..=128).contains(&keys.len())
        || keys.iter().any(|k| {
            !k.head_degrees.is_finite()
                || k.pelvis
                    .iter()
                    .chain(k.wrists.iter().flatten())
                    .chain(k.ankles.iter().flatten())
                    .any(|x| !x.is_finite())
        })
    {
        return Err("expected a positive figure height and 1–128 finite body keys".into());
    }
    let mut rig = Rig::default();
    let bone = |id: &str, parent: Option<&str>, x, y| Bone {
        id: id.into(),
        parent: parent.map(str::to_owned),
        rest: BoneTransform {
            x,
            y,
            ..Default::default()
        },
    };
    rig.bones.extend([
        bone("pelvis", None, 0., 0.),
        bone("chest", Some("pelvis"), 0., -0.30 * height),
        bone("head", Some("chest"), 0., -0.12 * height),
    ]);
    for key in keys {
        let id = format!("body-{}", key.frame);
        rig.playback.poses.push(NamedKeyframe {
            frame: key.frame.into(),
            value: id.clone(),
            easing: Easing::Linear,
        });
        rig.poses.push(NamedPose {
            id,
            bones: vec![
                PoseBone {
                    bone: "pelvis".into(),
                    delta: BoneTransform {
                        x: key.pelvis[0],
                        y: key.pelvis[1],
                        ..Default::default()
                    },
                },
                PoseBone {
                    bone: "head".into(),
                    delta: BoneTransform {
                        rotation_degrees: key.head_degrees,
                        ..Default::default()
                    },
                },
            ],
        });
    }
    for (i, side, sign) in [(0, "left", -1.), (1, "right", 1.)] {
        for arm in [true, false] {
            let (owner, upper, lower, end, dx, dy, lengths, bend) = if arm {
                (
                    "chest",
                    "arm",
                    "forearm",
                    "hand",
                    0.105,
                    -0.30,
                    [0.18 * height, 0.15 * height],
                    sign,
                )
            } else {
                (
                    "pelvis",
                    "thigh",
                    "shin",
                    "foot",
                    0.06,
                    0.,
                    [0.245 * height, 0.235 * height],
                    -sign,
                )
            };
            let [a, b, c] = [upper, lower, end].map(|name| format!("{side}-{name}"));
            let x = sign * dx * height;
            rig.bones.extend([
                bone(&a, Some(owner), x, 0.),
                bone(&b, Some(&a), lengths[0], 0.),
                bone(&c, Some(&b), lengths[1], 0.),
            ]);
            // Convert owner-space goals to each moving joint's local coordinates.
            let targets = keys
                .iter()
                .map(|key| {
                    let goal = if arm { key.wrists[i] } else { key.ankles[i] };
                    (
                        key.frame,
                        [
                            goal[0] - key.pelvis[0] - x,
                            goal[1] - key.pelvis[1] - dy * height,
                        ],
                    )
                })
                .collect::<Vec<_>>();
            let chain = limb_rig([0., 0.], lengths, bend, &targets)?;
            for (k, (pose, limb)) in rig.poses.iter_mut().zip(chain.poses).enumerate() {
                let mut counter = 0.;
                for (mut joint, name) in limb.bones.into_iter().zip([&a, &b]) {
                    counter -= joint.delta.rotation_degrees;
                    joint.bone = name.clone();
                    pose.bones.push(joint);
                }
                // Cancel both parent rotations. Linear interpolation preserves
                // their sum between poses, including through the signed seam.
                let angle = if arm {
                    grip.filter(|(side, _)| *side == i)
                        .map(|(_, angles)| angles[k])
                } else {
                    Some(0.)
                };
                if let Some(angle) = angle {
                    pose.bones.push(PoseBone {
                        bone: c.clone(),
                        delta: BoneTransform {
                            rotation_degrees: counter + angle,
                            ..Default::default()
                        },
                    });
                }
            }
        }
    }
    Ok(rig)
}
