//! Native product stages. Coordinates are right-handed with +Y up.
use crate::{Color, Layer};
use rve_scene::{Content, Easing, Keyframe, scene3d::*};

#[derive(Clone, Copy, Debug)]
pub enum Finish {
    Steel,
    Gold,
    Leather,
    Sapphire,
    Porcelain,
    Walnut,
    Fabric,
    Stone,
}

impl Finish {
    pub fn material(self, id: impl Into<String>) -> Material3d {
        // Colours are sRGB. Only the glass preset needs the transparent pass.
        let (rgb, metallic, roughness, bump_strength) = match self {
            Self::Steel => ([0.82, 0.85, 0.89], 0.94, 0.22, 0.0),
            Self::Gold => ([1.0, 0.76, 0.37], 0.92, 0.24, 0.0),
            Self::Leather => ([0.34, 0.15, 0.07], 0.0, 0.65, 0.35),
            Self::Sapphire => ([0.23, 0.34, 0.45], 0.0, 0.07, 0.0),
            Self::Porcelain => ([0.96, 0.94, 0.86], 0.0, 0.21, 0.0),
            Self::Walnut => ([0.37, 0.21, 0.13], 0.0, 0.49, 0.15),
            Self::Fabric => ([0.15, 0.24, 0.35], 0.0, 0.86, 0.48),
            Self::Stone => ([0.47, 0.48, 0.5], 0.0, 0.78, 0.56),
        };
        let glass = matches!(self, Self::Sapphire);
        Material3d {
            id: id.into(),
            base_rgba: [rgb[0], rgb[1], rgb[2], 1.0],
            alpha: if glass {
                AlphaMode3d::Blend {}
            } else {
                AlphaMode3d::Opaque {}
            },
            diffuse: 0.6,
            specular_rgb: [0.4; 3],
            shininess: 96.,
            cull: CullMode3d::Back,
            pbr: Some(PbrMaterial3d {
                metallic,
                roughness,
                bump_strength,
                bump_scale: 85.,
                sheen: if matches!(self, Self::Fabric) {
                    0.65
                } else {
                    0.
                },
                transmission: if glass { 0.98 } else { 0. },
                ior: if glass { 1.76 } else { 1.5 },
                ..Default::default()
            }),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Shot {
    pub frame: u32,
    pub eye: [f64; 3],
    pub target: [f64; 3],
}

#[derive(Clone, Copy, Debug)]
pub enum Coverage {
    Wide,
    OnFirst,
    OnSecond,
    Insert([f64; 3]),
}

fn rotation([x, y, z]: [f64; 3]) -> [f64; 4] {
    // Local -Z looks at the target. Yaw followed by pitch keeps the horizon level.
    let (sy, cy) = (0.5 * x.atan2(z)).sin_cos();
    let (sp, cp) = (-0.5 * y.atan2(x.hypot(z))).sin_cos();
    [cy * sp, sy * cp, -sy * sp, cy * cp]
}

#[derive(Clone, Debug)]
pub struct Stage(pub Scene3d);
/// Dialogue geometry sampled from the final stage camera.
#[derive(Clone, Debug, serde::Serialize)]
pub struct DialogueBoard {
    eyes: [[f64; 3]; 2],
    views: Vec<DialogueView>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    moving_eyes: Vec<[[f64; 3]; 2]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    axis_breaks: Vec<[u32; 2]>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct DialogueView {
    pub start: u32,
    pub end: u32,
    pub camera: [f64; 3],
    pub forward: [f64; 3],
    pub screen: [Option<[f64; 2]>; 2],
    pub axis_distance: f64,
    pub axis_break: bool,
}

impl Stage {
    /// Inspect all held poses, including keys introduced after dialogue_cuts.
    pub fn dialogue_board(
        &self,
        eyes: [[f64; 3]; 2],
        frames: u32,
    ) -> Result<DialogueBoard, String> {
        self.sample_dialogue(eyes, frames, None)
    }

    /// Evaluate the final animated lens pose and both eye paths at each output frame.
    pub fn moving_dialogue_board(
        &self,
        paths: [&[WorldMark]; 2],
        frames: u32,
    ) -> Result<DialogueBoard, String> {
        // Bound the materialized report and its worst-case Step tracks together.
        if !(1..=36_000).contains(&frames) {
            return Err("expected 1..=36000 moving board frames".into());
        }
        for path in paths {
            check_marks(path, frames)?;
        }
        self.sample_dialogue(paths.map(|p| p[0].point), frames, Some(paths))
    }

    fn sample_dialogue(
        &self,
        initial: [[f64; 3]; 2],
        frames: u32,
        paths: Option<[&[WorldMark]; 2]>,
    ) -> Result<DialogueBoard, String> {
        use rve_scene::{FrameSample, scene3d_eval::sample_camera3d};
        if frames == 0 {
            return Err("expected a positive dialogue duration".into());
        }
        let camera = &self.0.camera;
        let Projection3d::Perspective {
            vertical_fov_degrees: fov,
        } = camera.projection
        else {
            return Err("dialogue board requires perspective".into());
        };
        self.0
            .validate_source(frames.into(), &Default::default(), "dialogue")
            .map_err(|e| e.to_string())?;
        let mut starts = std::collections::BTreeSet::from([0, frames]);
        let tracks = &camera.animations;
        // Separate rotation and translation edits can introduce independent cuts.
        for (frame, easing) in tracks
            .translation
            .iter()
            .flat_map(|t| t.keyframes.iter().map(|k| (k.frame, k.easing)))
            .chain(tracks.rotation.iter().map(|k| (k.frame, k.easing)))
        {
            if frame >= u64::from(frames) {
                return Err(format!("camera key outside clip at frame {frame}"));
            }
            if paths.is_none() && !matches!(easing, Easing::Step) {
                return Err(format!(
                    "expected held camera keys at frame {frame}, use moving_dialogue_board for motion"
                ));
            }
            starts.insert(frame as u32);
        }
        let starts: Vec<_> = if paths.is_some() {
            (0..=frames).collect()
        } else {
            starts.into_iter().collect()
        };
        let mut views = Vec::new();
        let mut moving_eyes = Vec::new();
        let mut axis_breaks: Vec<[u32; 2]> = Vec::new();
        let mut initial_side = None;
        let focal = 0.5 / (0.5 * fov.to_radians()).tan();
        let aspect = f64::from(self.0.width) / f64::from(self.0.height);
        for pair in starts.windows(2) {
            let start = pair[0];
            let eyes = if let Some(paths) = paths {
                let positions = paths.map(|path| mark_at(path, start));
                moving_eyes.push(positions);
                positions
            } else {
                initial
            };
            let [a, b] = eyes;
            let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
            let span = dx.hypot(dz);
            if !eyes.iter().flatten().all(|n| n.is_finite()) || !span.is_finite() || span < 1e-6 {
                return Err(format!(
                    "expected distinct finite XZ eye marks at frame {start}"
                ));
            }
            let pose = sample_camera3d(
                camera,
                FrameSample::integer(start.into()),
                "dialogue.camera",
            )
            .map_err(|e| e.to_string())?
            .pose;
            let c = pose.translation;
            let inverse = pose
                .rotation
                .inverse()
                .map_err(|e| e.to_string())?
                .rotation_matrix();
            let [fx, fy, fz, _] = pose
                .rotation
                .rotation_matrix()
                .transform([0., 0., -1., 0.])
                .map_err(|e| e.to_string())?;
            let mut screen = [None; 2];
            for (point, slot) in eyes.iter().zip(&mut screen) {
                let [x, y, z, _] = inverse
                    .transform([point[0] - c[0], point[1] - c[1], point[2] - c[2], 0.])
                    .map_err(|e| e.to_string())?;
                if -z >= camera.near && -z <= camera.far {
                    // Keep offscreen coordinates so a cropped shoulder still has a side.
                    let uv = [0.5 + focal * x / (-z * aspect), 0.5 - focal * y / -z];
                    if !uv.iter().all(|n| n.is_finite()) {
                        return Err("eye projection overflow".into());
                    }
                    *slot = Some(uv);
                }
            }
            let axis_distance = (dx / span) * (c[2] - a[2]) - (dz / span) * (c[0] - a[0]);
            if !axis_distance.is_finite() {
                return Err("dialogue axis overflow".into());
            }
            let axis_break = axis_distance.abs() <= span * 1e-9
                || *initial_side.get_or_insert(axis_distance.is_sign_positive())
                    != axis_distance.is_sign_positive();
            // A single interval may span several cuts or many moving samples.
            if axis_break {
                if let Some(last) = axis_breaks.last_mut().filter(|r| r[1] == start) {
                    last[1] = pair[1];
                } else {
                    axis_breaks.push([start, pair[1]]);
                }
            }
            views.push(DialogueView {
                start,
                end: pair[1],
                camera: c,
                forward: [fx, fy, fz],
                screen,
                axis_distance,
                axis_break,
            });
        }
        Ok(DialogueBoard {
            eyes: initial,
            views,
            moving_eyes,
            axis_breaks,
        })
    }
}

impl DialogueBoard {
    fn moving_overlay(
        &self,
        prefix: &str,
        [x, y, w, h]: [f64; 4],
        r: f64,
        map: impl Fn([f64; 3]) -> [f64; 2] + Copy,
    ) -> Result<Vec<Layer>, String> {
        use crate::{Animation, Keyframe, design::Pen};
        // Keep one shared XZ scale for the entire move, even when the speakers walk.
        let marks: Vec<_> = self.moving_eyes.iter().map(|p| p.map(map)).collect();
        let mut axis = Vec::with_capacity(marks.len());
        for (i, [a, b]) in marks.iter().enumerate() {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let length = dx.hypot(dy);
            if !length.is_finite() || length <= 0. {
                return Err(format!("unrepresentable map axis at frame {i}"));
            }
            axis.push([length, dy.atan2(dx).to_degrees()]);
        }
        let track = |name: &str, sample: &dyn Fn(usize) -> f64| {
            let mut keys: Vec<Keyframe> = Vec::new();
            for i in 0..marks.len() {
                let value = sample(i);
                if keys.last().is_none_or(|k| k.value != value) {
                    keys.push(Keyframe::with_easing(i as u32, value, crate::Easing::Step));
                }
            }
            Animation::new(name, keys)
        };
        let mut layers = vec![
            Layer::rect(
                format!("{prefix}-panel"),
                x,
                y,
                w,
                h,
                Color::rgba(0.03, 0.06, 0.12, 0.94),
            ),
            Pen::ribbon(&[[0., 0.], [1., 0.]], &[r * 0.24; 2])?
                .draw(
                    &format!("{prefix}-axis"),
                    Color::rgb(0.55, 0.64, 0.78),
                    true,
                    None,
                )
                .animate(track("x", &|i| marks[i][0][0]))
                .animate(track("y", &|i| marks[i][0][1]))
                .animate(track("scale_x", &|i| axis[i][0]))
                .animate(track("rotation_degrees", &|i| axis[i][1])),
        ];
        for (actor, paint) in [Color::rgb(1., 0.66, 0.22), Color::rgb(0.21, 0.85, 0.85)]
            .into_iter()
            .enumerate()
        {
            layers.push(
                Layer::circle(format!("{prefix}-actor-{actor}"), 0., 0., r, paint)
                    .animate(track("x", &|i| marks[i][actor][0]))
                    .animate(track("y", &|i| marks[i][actor][1])),
            );
        }
        // Only allocate the arrow/dot and normal/warning combinations actually seen.
        let kind = |v: &DialogueView| (v.axis_break, v.forward[0].hypot(v.forward[2]) < 1e-9);
        for (warning, dot) in [(false, false), (true, false), (false, true), (true, true)] {
            let selected = |v: &DialogueView| kind(v) == (warning, dot);
            if !self.views.iter().any(selected) {
                continue;
            }
            let paint = if warning {
                Color::rgb(1., 0.18, 0.26)
            } else {
                Color::rgb(0.94, 0.98, 1.)
            };
            let id = format!("{prefix}-camera-{}-{}", u8::from(warning), u8::from(dot));
            let marker = if dot {
                Layer::circle(id, 0., 0., r * 0.7, paint)
            } else {
                Pen::default()
                    .start([2. * r, 0.])
                    .line([-r, r])
                    .line([-0.4 * r, 0.])
                    .line([-r, -r])
                    .close()
                    .draw(&id, paint, true, None)
                    .animate(track("rotation_degrees", &|i| {
                        let [dx, _, dz] = self.views[i].forward;
                        dz.atan2(dx).to_degrees()
                    }))
            };
            layers.push(
                marker
                    .animate(track("x", &|i| map(self.views[i].camera)[0]))
                    .animate(track("y", &|i| map(self.views[i].camera)[1]))
                    .animate(track("opacity", &|i| {
                        if selected(&self.views[i]) { 1. } else { 0. }
                    })),
            );
        }
        Ok(layers)
    }

    pub fn axis_breaks(&self) -> &[[u32; 2]] {
        &self.axis_breaks
    }

    pub fn views(&self) -> &[DialogueView] {
        &self.views
    }

    /// A shared world scale prevents the marks from drifting between cuts.
    pub fn overlay(&self, prefix: &str, panel: [f64; 4]) -> Result<Vec<Layer>, String> {
        use crate::design::Pen;
        let [x, y, w, h] = panel;
        if prefix.is_empty()
            || !panel.iter().all(|n| n.is_finite())
            || x < 0.
            || y < 0.
            || w < 96.
            || h < 96.
            || (self.moving_eyes.is_empty() && self.views.len() > 128)
        {
            return Err("expected an ID, nonnegative origin, at least 96 px per dimension and at most 128 shots".into());
        }
        let mut lo = self.eyes[0];
        let mut hi = lo;
        for p in self
            .eyes
            .iter()
            .chain(self.moving_eyes.iter().flatten())
            .chain(self.views.iter().map(|v| &v.camera))
        {
            for i in [0, 2] {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let r = (w.min(h) * 0.05).min(18.);
        let scale = ((w - 6. * r) / (hi[0] - lo[0])).min((h - 6. * r) / (hi[2] - lo[2]));
        if !scale.is_finite() || scale <= 0. {
            return Err("invalid map scale".into());
        }
        let map = |p: [f64; 3]| {
            [
                x + w * 0.5 + ((p[0] - lo[0]) - (hi[0] - lo[0]) * 0.5) * scale,
                y + h * 0.5 + ((p[2] - lo[2]) - (hi[2] - lo[2]) * 0.5) * scale,
            ]
        };
        if !self.moving_eyes.is_empty() {
            return self.moving_overlay(prefix, panel, r, map);
        }
        let marks = self.eyes.map(map);
        let mut layers = vec![
            Layer::rect(
                format!("{prefix}-panel"),
                x,
                y,
                w,
                h,
                Color::rgba(0.03, 0.06, 0.12, 0.94),
            ),
            Pen::ribbon(&marks, &[r * 0.24; 2])?.draw(
                &format!("{prefix}-axis"),
                Color::rgb(0.55, 0.64, 0.78),
                true,
                None,
            ),
        ];
        for (i, [cx, cy]) in marks.into_iter().enumerate() {
            let paint = if i == 0 {
                Color::rgb(1., 0.66, 0.22)
            } else {
                Color::rgb(0.21, 0.85, 0.85)
            };
            layers.push(Layer::circle(
                format!("{prefix}-actor-{i}"),
                cx,
                cy,
                r,
                paint,
            ));
        }
        for view in &self.views {
            let [cx, cy] = map(view.camera);
            let [dx, _, dz] = view.forward;
            let length = dx.hypot(dz);
            let paint = if view.axis_break {
                Color::rgb(1., 0.18, 0.26)
            } else {
                Color::rgb(0.94, 0.98, 1.)
            };
            let id = format!("{prefix}-camera-{}", view.start);
            // A vertical lens has no XZ heading. Use a dot instead of inventing one.
            let marker = if length < 1e-9 {
                Layer::circle(id, cx, cy, r * 0.7, paint)
            } else {
                let point = |f: f64, s: f64| {
                    [
                        cx + r * (f * dx - s * dz) / length,
                        cy + r * (f * dz + s * dx) / length,
                    ]
                };
                Pen::default()
                    .start(point(2., 0.))
                    .line(point(-1., 1.))
                    .line(point(-0.4, 0.))
                    .line(point(-1., -1.))
                    .close()
                    .draw(&id, paint, true, None)
            };
            layers.push(marker.frames(view.start, view.end));
        }
        Ok(layers)
    }
}

impl Stage {
    pub fn studio(width: u32, height: u32) -> Self {
        let lights = [
            ("key", [3., 4., 4.], [1., 0.93, 0.85], 2.2),
            ("fill", [-4., 2., 3.], [0.72, 0.85, 1.], 1.1),
            ("rim", [1., 3., -4.], [1., 0.95, 0.89], 2.4),
        ]
        .into_iter()
        .map(|(id, dir, linear_rgb, intensity)| DirectionalLight3d {
            id: id.into(),
            emitter: None,
            position_tracks: vec![],
            rotation_xyzw: rotation(dir),
            rotation_keys: vec![],
            linear_rgb,
            intensity,
            intensity_keys: vec![],
            shadow: Shadow3d::None {},
        })
        .collect();
        Self(Scene3d {
            width,
            height,
            lights,
            ambient_rgb: [0.25; 3],
            clear_rgba: [0.03, 0.05, 0.08, 1.],
            samples: SpatialSamples3d::Center,
            environment_asset: None,
            objects: vec![],
            meshes: vec![],
            materials: vec![],
            camera: Camera3d {
                pose: Pose3d {
                    translation: [0., 0., 6.],
                    rotation_xyzw: [0., 0., 0., 1.],
                },
                projection: Projection3d::Perspective {
                    vertical_fov_degrees: 36.,
                },
                near: 0.05,
                far: 1000.,
                animations: PoseAnimation3d {
                    translation: vec![],
                    rotation: vec![],
                },
                focus_object: None,
                depth_of_field: None,
                atmosphere: None,
            },
        })
    }

    pub fn object(
        mut self,
        id: impl Into<String>,
        source: MeshSource3d,
        finish: Finish,
        translation: [f64; 3],
    ) -> Self {
        let id = id.into();
        self.0.meshes.push(Mesh3d {
            id: id.clone(),
            source,
        });
        self.0.materials.push(finish.material(&id));
        self.0.objects.push(Object3d {
            id: id.clone(),
            mesh: id.clone(),
            material: id,
            transform: Transform3d {
                translation,
                rotation_xyzw: [0., 0., 0., 1.],
                scale: [1.; 3],
            },
            animations: TransformAnimation3d {
                translation: vec![],
                scale: vec![],
                rotation: vec![],
            },
            casts_shadow: !matches!(finish, Finish::Sapphire),
            receives_shadow: true,
        });
        self
    }

    pub fn lens(mut self, fov_degrees: f64, focus: Option<DepthOfField3d>) -> Self {
        self.0.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: fov_degrees,
        };
        self.0.camera.depth_of_field = focus;
        self
    }

    pub fn camera_path(self, shots: &[Shot]) -> Result<Self, String> {
        self.camera_keys(shots, Easing::Linear)
    }

    /// Cut between subjects without moving the camera across their dialogue axis.
    pub fn dialogue_cuts(
        self,
        eyes: [[f64; 3]; 2],
        reverse_side: bool,
        cuts: &[(u32, Coverage)],
    ) -> Result<Self, String> {
        let [a, b] = eyes;
        let dx = b[0] - a[0];
        let dz = b[2] - a[2];
        let span = dx.hypot(dz);
        let Projection3d::Perspective {
            vertical_fov_degrees: fov,
        } = self.0.camera.projection
        else {
            return Err("dialogue cuts require perspective".into());
        };
        let half = (fov.to_radians() * 0.5).tan();
        let width = half * f64::from(self.0.width) / f64::from(self.0.height);
        if !eyes.iter().flatten().all(|x| x.is_finite())
            || !span.is_finite()
            || span < 1e-6
            || !width.is_finite()
            || width <= 0.
        {
            return Err("expected two separated eye marks and a valid lens".into());
        }
        let middle = std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
        let side = if reverse_side { -1. } else { 1. };
        let normal = [-dz / span * side, 0., dx / span * side];
        let offset =
            |point: [f64; 3], depth: f64| std::array::from_fn(|i| point[i] + normal[i] * depth);
        // Fit both eye marks inside the central 80 percent even in portrait.
        let wide = 0.625 * (span / width).max((a[1] - b[1]).abs() / half);
        let mut shots = Vec::with_capacity(cuts.len());
        for &(frame, view) in cuts {
            let (eye, target) = match view {
                Coverage::Wide => (offset(middle, wide), middle),
                Coverage::OnFirst | Coverage::OnSecond => {
                    let (near, far) = if matches!(view, Coverage::OnFirst) {
                        (b, a)
                    } else {
                        (a, b)
                    };
                    // Stay just behind the listener, with their shoulder at the frame edge.
                    let behind = [
                        near[0] + (near[0] - far[0]) * 0.35,
                        near[1],
                        near[2] + (near[2] - far[2]) * 0.35,
                    ];
                    (offset(behind, span * 0.38 * width.min(1.)), far)
                }
                Coverage::Insert(point) => {
                    // Keep the eye on the chosen side even for an off-axis prop.
                    let signed =
                        (point[0] - middle[0]) * normal[0] + (point[2] - middle[2]) * normal[2];
                    let mut eye = offset(point, span * 0.2 + (-signed).max(0.));
                    eye[1] += span * 0.32;
                    (eye, point)
                }
            };
            shots.push(Shot { frame, eye, target });
        }
        self.camera_keys(&shots, Easing::Step)
    }

    fn camera_keys(mut self, shots: &[Shot], easing: Easing) -> Result<Self, String> {
        if shots.first().is_none_or(|s| s.frame != 0)
            || shots.windows(2).any(|p| p[0].frame >= p[1].frame)
        {
            return Err("camera keys must start at zero and strictly increase".into());
        }
        let mut keys: Vec<QuaternionKeyframe3d> = Vec::new();
        for shot in shots {
            let offset = std::array::from_fn(|i| shot.eye[i] - shot.target[i]);
            if offset.iter().any(|v| !v.is_finite()) || offset == [0.; 3] {
                return Err("invalid camera eye or target".into());
            }
            let mut q = rotation(offset);
            // Avoid a full revolution when yaw crosses the signed angle boundary.
            if keys.last().is_some_and(|last| {
                last.value_xyzw
                    .iter()
                    .zip(q)
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
                    < 0.
            }) {
                q = q.map(|v| -v);
            }
            keys.push(QuaternionKeyframe3d {
                frame: shot.frame.into(),
                value_xyzw: q,
                easing,
            });
        }
        self.0.camera.pose = Pose3d {
            translation: shots[0].eye,
            rotation_xyzw: keys[0].value_xyzw,
        };
        let translation = [Axis3d::X, Axis3d::Y, Axis3d::Z]
            .into_iter()
            .enumerate()
            .map(|(i, axis)| AxisTrack3d {
                axis,
                keyframes: shots
                    .iter()
                    .map(|s| Keyframe {
                        frame: s.frame.into(),
                        value: s.eye[i],
                        easing,
                    })
                    .collect(),
            })
            .collect();
        self.0.camera.animations = PoseAnimation3d {
            translation,
            rotation: keys,
        };
        Ok(self)
    }

    pub fn layer(self, id: impl Into<String>) -> Layer {
        Layer::native(
            id,
            0.,
            0.,
            Content::Scene3d {
                scene: self.0.into(),
            },
            Color::rgb(1., 1., 1.),
        )
    }
}

impl Stage {
    /// Bake a smooth arc in XZ. Sampling by angle avoids long straight chords.
    pub fn orbit(
        self,
        target: [f64; 3],
        radius: f64,
        elevation: f64,
        yaw: [f64; 2],
        last_frame: u32,
    ) -> Result<Self, String> {
        let span = yaw[1] - yaw[0];
        if last_frame == 0
            || !radius.is_finite()
            || radius <= 0.
            || !span.is_finite()
            || span.abs() > 3600.
            || !(-90.0..90.0).contains(&elevation)
            || elevation == -90.
        {
            return Err("orbit requires positive radius/duration, elevation inside ±90° and at most ten turns".into());
        }
        let segments = ((span.abs() / 5.).ceil() as u32).max(1).min(last_frame);
        if span.abs() / f64::from(segments) >= 180. {
            return Err("orbit crosses a half turn per frame".into());
        }
        let (pitch, flat) = elevation.to_radians().sin_cos();
        let shots: Vec<_> = (0..=segments)
            .map(|i| {
                let frame = (u64::from(i) * u64::from(last_frame) / u64::from(segments)) as u32;
                let (x, z) = (yaw[0] + span * f64::from(frame) / f64::from(last_frame))
                    .to_radians()
                    .sin_cos();
                Shot {
                    frame,
                    target,
                    eye: [
                        target[0] + x * flat * radius,
                        target[1] + pitch * radius,
                        target[2] + z * flat * radius,
                    ],
                }
            })
            .collect();
        self.camera_path(&shots)
    }

    pub fn terrain(self, id: &str, size: [f64; 2], height: f64, seed: u64, finish: Finish) -> Self {
        self.object(
            id,
            MeshSource3d::Heightfield {
                size,
                subdivisions: [32, 32],
                amplitude: height,
                frequency: 2.,
                seed,
            },
            finish,
            [0.; 3],
        )
    }

    pub fn pedestal(self, id: &str, radius: f64, height: f64, finish: Finish) -> Self {
        // Place the support below the origin so authored products can sit at y=0.
        self.object(
            id,
            MeshSource3d::Cylinder {
                radius_top: radius,
                radius_bottom: radius,
                height,
                radial_segments: 64,
            },
            finish,
            [0., -height / 2., 0.],
        )
    }
}

// Anchor coordinates are child pixels. The world path is shared with camera tracking.
#[derive(Clone, Copy, Debug)]
pub struct WorldMark {
    pub frame: u32,
    pub point: [f64; 3],
}

impl WorldMark {
    /// Sample a ballistic arc with the specified clearance above the higher endpoint.
    pub fn jump(self, landing: Self, clearance: f64) -> Result<Vec<Self>, String> {
        let n = landing.frame.saturating_sub(self.frame);
        if !(2..=300_000).contains(&n)
            || !clearance.is_finite()
            || clearance <= 0.
            || self
                .point
                .iter()
                .chain(&landing.point)
                .any(|v| !v.is_finite())
        {
            return Err(
                "expected finite endpoints, 2..=300000 frames and positive clearance".into(),
            );
        }
        // Constant vertical acceleration. Unequal heights move the apex in time.
        let apex = self.point[1].max(landing.point[1]) + clearance;
        let lift = ((apex - self.point[1]).sqrt() + (apex - landing.point[1]).sqrt()).powi(2);
        let mut marks = vec![self];
        for i in 1..n {
            let t = f64::from(i) / f64::from(n);
            let mut point =
                std::array::from_fn(|j| self.point[j] * (1. - t) + landing.point[j] * t);
            point[1] += lift * t * (1. - t);
            if point.iter().any(|v| !v.is_finite()) {
                return Err("jump out of range".into());
            }
            marks.push(Self {
                frame: self.frame + i,
                point,
            });
        }
        marks.push(landing);
        Ok(marks)
    }
}

/// Arrival at a rectangular platform's top centre, with a planted hold.
#[derive(Clone, Copy, Debug)]
pub struct PlatformStop {
    pub arrival: WorldMark,
    pub half_xz: [f64; 2],
    pub takeoff: u32,
}

/// Separate root and camera paths. Contacts use the original clip clock.
#[derive(Clone, Debug)]
pub struct JumpRoute {
    pub feet: Vec<WorldMark>,
    pub camera: Vec<WorldMark>,
    pub landings: Vec<u32>,
}

impl JumpRoute {
    pub fn plan(
        stops: &[PlatformStop],
        sole_half_xz: [f64; 2],
        clearance: f64,
        lead: u32,
    ) -> Result<Self, String> {
        if !(2..=128).contains(&stops.len())
            || stops[0].arrival.frame != 0
            || lead == 0
            || sole_half_xz.iter().any(|v| !v.is_finite() || *v <= 0.)
        {
            return Err(
                "expected 2..128 stops from frame zero, positive lead and foot extents".into(),
            );
        }
        for (i, stop) in stops.iter().enumerate() {
            if stop.takeoff < stop.arrival.frame
                || stop.takeoff >= 36_000
                || stop
                    .arrival
                    .point
                    .iter()
                    .any(|x| !x.is_finite() || x.abs() > 1e6)
                || stop
                    .half_xz
                    .iter()
                    .zip(sole_half_xz)
                    .any(|(&h, s)| !h.is_finite() || h < s || h > 1e6)
            {
                return Err(format!(
                    "invalid clock, centre or foot support at platform {i}"
                ));
            }
        }
        let mut route = Self {
            feet: vec![stops[0].arrival],
            camera: vec![stops[0].arrival],
            landings: Vec::new(),
        };
        for pair in stops.windows(2) {
            let [from, to] = [pair[0], pair[1]];
            let launch = WorldMark {
                frame: from.takeoff,
                ..from.arrival
            };
            let pan = launch
                .frame
                .checked_sub(lead)
                .filter(|&f| f >= from.arrival.frame)
                .ok_or("camera lead exceeds planted hold")?;
            let arc = launch.jump(to.arrival, clearance)?;
            // Intersect each rendered linear segment with the expanded deck.
            // Endpoint-only testing misses narrow platforms between frames.
            for segment in arc.windows(2) {
                for (i, deck) in stops.iter().enumerate() {
                    if deck.intersects(segment[0].point, segment[1].point, sole_half_xz) {
                        return Err(format!(
                            "foot penetrates platform {i} between frames {} and {}",
                            segment[0].frame, segment[1].frame
                        ));
                    }
                }
            }
            route.feet.push(launch);
            route.feet.extend(arc.into_iter().skip(1));
            route.landings.push(to.arrival.frame);
            // Do not copy the vertical bounce into the lens. Ease toward the
            // landing before launch, keeping long stationary holds sparse.
            if pan > from.arrival.frame {
                route.camera.push(WorldMark {
                    frame: pan,
                    ..from.arrival
                });
            }
            for frame in pan + 1..to.arrival.frame {
                let t = f64::from(frame - pan) / f64::from(to.arrival.frame - pan);
                let k = t * t * (3. - 2. * t);
                route.camera.push(WorldMark {
                    frame,
                    point: std::array::from_fn(|i| {
                        from.arrival.point[i] * (1. - k) + to.arrival.point[i] * k
                    }),
                });
            }
            route.camera.push(to.arrival);
        }
        Ok(route)
    }
}

impl PlatformStop {
    fn intersects(self, a: [f64; 3], b: [f64; 3], foot: [f64; 2]) -> bool {
        let centre = self.arrival.point;
        if a[1].min(b[1]) >= centre[1] {
            return false;
        }
        let (mut enter, mut leave) = (0_f64, 1_f64);
        for (i, axis) in [0, 2].into_iter().enumerate() {
            let radius = self.half_xz[i] + foot[i];
            let d = b[axis] - a[axis];
            let offset = centre[axis] - a[axis];
            if d == 0. {
                if offset.abs() > radius {
                    return false;
                }
                continue;
            }
            let l = (offset - radius) / d;
            let r = (offset + radius) / d;
            enter = enter.max(l.min(r));
            leave = leave.min(l.max(r));
            if enter > leave {
                return false;
            }
        }
        // Solid columns extend downward. Equality at the top is legal contact.
        let t = if b[1] < a[1] { leave } else { enter };
        a[1] * (1. - t) + b[1] * t < centre[1]
    }
}

#[derive(Clone, Debug)]
pub struct Billboard {
    pub artwork: crate::Film,
    pub anchor: [f64; 2],
    pub units_per_pixel: f64,
    pub path: Vec<WorldMark>,
}

fn check_marks(path: &[WorldMark], duration: u32) -> Result<(), String> {
    if path.first().is_none_or(|k| k.frame != 0)
        || path.windows(2).any(|p| p[0].frame >= p[1].frame)
        || path
            .iter()
            .any(|k| k.frame >= duration || !k.point.iter().all(|v| v.is_finite()))
    {
        return Err("expected finite ordered world marks from frame zero inside the clip".into());
    }
    Ok(())
}

fn mark_at(path: &[WorldMark], frame: u32) -> [f64; 3] {
    let next = path.partition_point(|k| k.frame <= frame);
    let a = path[next - 1];
    let Some(b) = path.get(next) else {
        return a.point;
    };
    let t = f64::from(frame - a.frame) / f64::from(b.frame - a.frame);
    std::array::from_fn(|j| a.point[j] + (b.point[j] - a.point[j]) * t)
}

impl Stage {
    /// Move a rigid assembly along a shared root path, keeping local offsets.
    pub fn travel(mut self, ids: &[&str], path: &[WorldMark]) -> Result<Self, String> {
        check_marks(path, u32::MAX)?;
        if ids.is_empty() || ids.len().saturating_mul(path.len()) > 300_000 {
            return Err("expected 1..=300000 object marks".into());
        }
        for id in ids {
            let object = self
                .0
                .objects
                .iter_mut()
                .find(|obj| obj.id == *id)
                .ok_or_else(|| format!("missing object {id}"))?;
            if !object.animations.translation.is_empty() {
                return Err(format!("{id} already has translation tracks"));
            }
            // Initial object positions are local to the moving root.
            for (i, axis) in [Axis3d::X, Axis3d::Y, Axis3d::Z].into_iter().enumerate() {
                let offset = object.transform.translation[i];
                let keyframes = path
                    .iter()
                    .map(|m| Keyframe {
                        frame: m.frame.into(),
                        value: m.point[i] + offset,
                        easing: Easing::Linear,
                    })
                    .collect();
                object
                    .animations
                    .translation
                    .push(AxisTrack3d { axis, keyframes });
            }
        }
        Ok(self)
    }

    /// Follow the same marks as the performer. Separate offsets allow lead room.
    pub fn follow(
        self,
        path: &[WorldMark],
        eye_offset: [f64; 3],
        aim_offset: [f64; 3],
    ) -> Result<Self, String> {
        check_marks(path, u32::MAX)?;
        let shots: Vec<_> = path
            .iter()
            .map(|mark| Shot {
                frame: mark.frame,
                eye: std::array::from_fn(|i| mark.point[i] + eye_offset[i]),
                target: std::array::from_fn(|i| mark.point[i] + aim_offset[i]),
            })
            .collect();
        self.camera_path(&shots)
    }

    /// Project animated child films through the stage camera. An optional
    /// separate foreground pass covers the cast without masking the HUD.
    pub fn paper_cast(
        self,
        cast: Vec<Billboard>,
        foreground: Option<Stage>,
    ) -> Result<crate::Film, String> {
        self.assemble_cast(cast, foreground, &[])
    }

    /// Schedule appearances on the shared film clock and draw a screen-space
    /// counter once per constant population interval, including zero.
    pub fn roster_cast(
        self,
        cast: Vec<(Billboard, Vec<std::ops::Range<u32>>)>,
        foreground: Option<Stage>,
        mut counter: impl FnMut(usize, u32) -> Vec<Layer>,
    ) -> Result<crate::Film, String> {
        let frames = cast.first().ok_or("empty cast")?.0.artwork.duration_frames;
        if cast.len() > 128 || frames == 0 || u64::from(frames) * cast.len() as u64 > 300_000 {
            return Err("expected 1..128 actors and 1..300000 actor frames".into());
        }
        let mut events = std::collections::BTreeMap::new();
        for (i, (_, windows)) in cast.iter().enumerate() {
            // Adjacent intervals should be a single appearance.
            if windows.is_empty()
                || windows.iter().any(|w| w.is_empty() || w.end > frames)
                || windows.windows(2).any(|pair| pair[0].end >= pair[1].start)
            {
                return Err(format!(
                    "actor {i} needs ordered, separated, nonempty in-clip appearances"
                ));
            }
            for w in windows {
                *events.entry(w.start).or_insert(0i32) += 1;
                *events.entry(w.end).or_insert(0i32) -= 1;
            }
        }
        let (actors, windows): (Vec<_>, Vec<_>) = cast.into_iter().unzip();
        let mut film = self.assemble_cast(actors, foreground, &windows)?;
        let (mut count, mut start) = (0i32, 0);
        events.entry(frames).or_default();
        for (end, delta) in events {
            // A simultaneous replacement must not flash zero or restart the HUD.
            if delta == 0 && end != frames {
                continue;
            }
            if start < end {
                for layer in counter(count as usize, start) {
                    film = film.add(layer.frames(start, end));
                }
            }
            count += delta;
            start = end;
        }
        Ok(film)
    }

    fn assemble_cast(
        self,
        cast: Vec<Billboard>,
        foreground: Option<Stage>,
        schedule: &[Vec<std::ops::Range<u32>>],
    ) -> Result<crate::Film, String> {
        use crate::{Animation, Camera, Film, FilmGroup, GroupBackground, merge_film_fonts};
        use rve_scene::{FrameSample, scene3d_eval::sample_camera3d};
        let first = cast.first().ok_or("empty cast")?;
        let (fps, frames) = (first.artwork.fps, first.artwork.duration_frames);
        if fps == 0
            || frames == 0
            || cast.len() > 128
            || u64::from(frames) * cast.len() as u64 > 300_000
        {
            return Err("expected positive fps, at most 128 actors and 300000 actor frames".into());
        }
        let (w, h) = (self.0.width, self.0.height);
        let camera = &self.0.camera;
        self.0
            .validate_source(frames.into(), &Default::default(), "backdrop")
            .map_err(|e| e.to_string())?;
        let mut lens = Camera::new(w.into(), h.into()).clip(camera.near, camera.far);
        lens.position = [0.; 3];
        match camera.projection {
            Projection3d::Perspective {
                vertical_fov_degrees: fov,
            } => lens.focal_length_px = 0.5 * f64::from(h) / (0.5 * fov.to_radians()).tan(),
            Projection3d::Orthographic { vertical_span } => {
                lens.orthographic = Some(f64::from(h) / vertical_span)
            }
        }
        // Sample each pose only once across the cast. Never interpolate across a camera cut.
        let fixed =
            camera.animations.translation.is_empty() && camera.animations.rotation.is_empty();
        let count = if fixed { 1 } else { frames };
        let mut views = Vec::with_capacity(count as usize);
        for frame in 0..count {
            let pose = sample_camera3d(camera, FrameSample::integer(frame.into()), "cast.camera")
                .map_err(|e| e.to_string())?
                .pose;
            let inverse = pose
                .rotation
                .inverse()
                .map_err(|e| e.to_string())?
                .rotation_matrix();
            views.push((pose.translation, inverse));
        }
        let mut actors = Film::new(w, h, fps, frames).camera(lens);
        for (index, actor) in cast.into_iter().enumerate() {
            let size = actor.units_per_pixel;
            if actor.artwork.fps != fps
                || actor.artwork.duration_frames != frames
                || actor.artwork.audio.is_some()
                || !size.is_finite()
                || size <= 0.
                || actor.anchor.iter().any(|x| !x.is_finite())
            {
                return Err(
                    "cast requires matching silent clips, finite anchors and positive world scale"
                        .into(),
                );
            }
            check_marks(&actor.path, frames)?;
            merge_film_fonts(&mut actors.fonts, &actor.artwork.fonts, "paper cast")?;
            let mut group = FilmGroup::new(actor.artwork, 0, frames, GroupBackground::RootOnly);
            let mut xy = [Vec::new(), Vec::new()];
            let mut depth = Vec::new();
            let end = if fixed {
                actor.path.last().unwrap().frame + 1
            } else {
                frames
            };
            let full = 0..frames;
            let spans = schedule
                .get(index)
                .map_or(std::slice::from_ref(&full), Vec::as_slice);
            // The cast lens sits at z=0 with a strictly positive near plane.
            // Clip before child expansion, retaining the original child clock.
            let hidden = |frame: u32| Keyframe {
                frame: frame.into(),
                value: 0.,
                easing: Easing::Step,
            };
            if spans[0].start > 0 {
                depth.push(hidden(0));
            }
            for span in spans {
                // Late entries after a fixed path ends still need its held pose.
                for frame in span.start..span.end.min(end).max(span.start + 1) {
                    let (eye, inverse) = &views[if fixed { 0 } else { frame as usize }];
                    let p = mark_at(&actor.path, frame);
                    // Subtract before rotation to retain precision at large world offsets.
                    let [x, y, z, _] = inverse
                        .transform([p[0] - eye[0], p[1] - eye[1], p[2] - eye[2], 0.])
                        .map_err(|e| e.to_string())?;
                    for (i, v) in [x, -y].into_iter().enumerate() {
                        // Identical step samples need just the first key of a hold.
                        let value = v - actor.anchor[i] * size;
                        if xy[i]
                            .last()
                            .is_some_and(|k: &crate::Keyframe| k.value == value)
                        {
                            continue;
                        }
                        let key_frame = if xy[i].is_empty() { 0 } else { frame };
                        xy[i].push(crate::Keyframe::with_easing(
                            key_frame,
                            value,
                            crate::Easing::Step,
                        ));
                    }
                    if depth.last().is_some_and(|k: &Keyframe| k.value == -z) {
                        continue;
                    }
                    depth.push(Keyframe {
                        frame: frame as u64,
                        value: -z,
                        easing: Easing::Step,
                    });
                }
                if span.end < frames {
                    depth.push(hidden(span.end));
                }
            }
            let [x, y] = xy;
            group.placement = group
                .placement
                .scale(size, size)
                .depth(depth[0].value)
                .animate(Animation::new("x", x))
                .animate(Animation::new("y", y));
            if depth.len() > 1 {
                group.placement.depth_keys = depth;
            }
            actors.groups.push(group);
        }
        // Render both 3D passes with identical extrinsics. Root-space captions remain unprojected.
        let mut foreground = foreground;
        if let Some(front) = &mut foreground {
            if (front.0.width, front.0.height) != (w, h) {
                return Err("foreground viewport mismatch".into());
            }
            front.0.camera = camera.clone();
            front.0.clear_rgba = [0.; 4];
            front.0.environment_asset = None;
            front
                .0
                .validate_source(frames.into(), &Default::default(), "foreground")
                .map_err(|e| e.to_string())?;
        }
        let back = Film::new(w, h, fps, frames).add(self.layer("backdrop"));
        let mut film = Film::parallel([back, actors])?;
        if let Some(front) = foreground {
            film = film.add(front.layer("foreground"));
        }
        Ok(film)
    }
}

impl Billboard {
    /// Arrange an editable cast around a common moving centre, near row first.
    pub fn formation(
        rows: u32,
        columns: u32,
        spacing: [f64; 2],
        path: &[WorldMark],
        mut draw: impl FnMut(u32, u32) -> Result<(crate::Film, [f64; 2], f64), String>,
    ) -> Result<Vec<Self>, String> {
        let count = rows.saturating_mul(columns);
        if !(1..=128).contains(&count)
            || !spacing.iter().all(|x| x.is_finite() && *x > 0.)
            || path.len().saturating_mul(count as usize) > 300_000
        {
            return Err(
                "expected 1..=128 performers, positive XZ spacing and at most 300000 marks".into(),
            );
        }
        check_marks(path, u32::MAX)?;
        let mut cast = Vec::with_capacity(count as usize);
        for row in 0..rows {
            for column in 0..columns {
                let (artwork, anchor, units_per_pixel) = draw(row, column)?;
                if u64::from(artwork.duration_frames) * u64::from(count) > 300_000 {
                    return Err("formation exceeds 300000 actor frames".into());
                }
                // Keep each row centred. A distinct child film owns names, poses and timing.
                let x = (f64::from(column) - 0.5 * f64::from(columns - 1)) * spacing[0];
                let z = -f64::from(row) * spacing[1];
                let marks = path
                    .iter()
                    .map(|m| WorldMark {
                        frame: m.frame,
                        point: [m.point[0] + x, m.point[1], m.point[2] + z],
                    })
                    .collect();
                cast.push(Self {
                    artwork,
                    anchor,
                    units_per_pixel,
                    path: marks,
                });
            }
        }
        Ok(cast)
    }
}
