//! Reusable procedural set pieces and an articulated 2D cast.
use crate::{
    Animation, Color, Film, Layer,
    dynamics::{BodyKey, body_rig},
    studio::{Finish, Stage},
};
use rve_scene::scene3d::*;

#[derive(Clone, Copy)]
pub enum Prop {
    Lodge,
    Pine,
    Car,
    StreetLamp,
}
impl Stage {
    pub fn dusk(mut self, wetness: f32) -> Result<Self, String> {
        if !(0.0..=1.).contains(&wetness) {
            return Err("invalid ground reflection".into());
        }
        let key = self
            .0
            .lights
            .iter_mut()
            .find(|l| l.id == "key")
            .ok_or("missing studio key")?;
        key.linear_rgb = [1., 0.64, 0.38];
        key.shadow = Shadow3d::Orthographic {
            origin: [6., 8., 8.],
            origin_translation_tracks: vec![],
            vertical_span: 18.,
            near: 0.1,
            far: 40.,
            resolution: 1024,
            bias_ndc: 0.003,
            filter: ShadowFilter3d::Pcf3x3,
        };
        self.0.samples = SpatialSamples3d::Fixed4;
        self.0.clear_rgba = [0.17, 0.21, 0.34, 1.];
        self.0.ambient_rgb = [0.14, 0.17, 0.24];
        self.0.camera.atmosphere = Some(Atmosphere3d {
            fog_density: 0.043,
            fog_start: 4.,
            fog_color_rgb: [0.32, 0.35, 0.49],
            ground_reflection: wetness,
            ground_horizon: 0.58,
            ssao_strength: 0.45,
            ..Default::default()
        });
        Ok(self)
    }
    pub fn place(
        mut self,
        prop: Prop,
        id: &str,
        origin: [f64; 3],
        scale: f64,
    ) -> Result<Self, String> {
        if id.is_empty()
            || !scale.is_finite()
            || scale <= 0.
            || !origin.iter().all(|x| x.is_finite())
        {
            return Err("invalid prop placement".into());
        }
        let mut parts = vec![];
        let mut add = |shape, finish, tint, p, q| parts.push((shape, finish, tint, p, q));
        let bevel = |size: [f64; 3]| MeshSource3d::BevelBox {
            size,
            bevel: size.into_iter().fold(f64::MAX, f64::min) * 0.13,
            segments: 2,
        };
        let cyl = |a, b, h| MeshSource3d::Cylinder {
            radius_top: a,
            radius_bottom: b,
            height: h,
            radial_segments: 20,
        };
        let upright = [0., 0., 0., 1.];
        let wood = [0.36, 0.17, 0.083, 1.];
        let dark = [0.08, 0.10, 0.13, 1.];
        let glow = [1., 0.71, 0.32, 1.];
        match prop {
            Prop::Lodge => {
                // A solid gable closes the attic from both sides of the orbit.
                add(
                    MeshSource3d::Loft {
                        rings: [-0.99, 0.99]
                            .map(|z| vec![[-1.6, 1.81, z], [1.6, 1.81, z], [0., 2.71, z]])
                            .to_vec(),
                    },
                    Finish::Walnut,
                    wood,
                    [0.; 3],
                    upright,
                );
                for z in [-1., 1.] {
                    let vertices = [[-1.6, 1.81, z], [1.6, 1.81, z], [0., 2.71, z]]
                        .map(|position| Vertex3d {
                            position,
                            normal: [0., 0., z],
                            color: [1.; 4],
                        })
                        .to_vec();
                    let triangles = vec![if z > 0. { [0, 1, 2] } else { [2, 1, 0] }];
                    add(
                        MeshSource3d::Indexed {
                            vertices,
                            triangles,
                        },
                        Finish::Walnut,
                        wood,
                        [0.; 3],
                        upright,
                    );
                }
                add(
                    bevel([0.09, 0.09, 0.06]),
                    Finish::Gold,
                    glow,
                    [0.21, 0.71, 1.11],
                    upright,
                );
                for y in [0.41, 1.06] {
                    add(
                        bevel([0.46, 0.43, 0.028]),
                        Finish::Walnut,
                        [0.26, 0.10, 0.05, 1.],
                        [0., y, 1.09],
                        upright,
                    );
                }
                add(
                    bevel([0.89, 0.12, 0.48]),
                    Finish::Stone,
                    dark,
                    [0., 0.06, 1.24],
                    upright,
                );
                add(
                    bevel([3., 1.9, 2.]),
                    Finish::Stone,
                    [0.77, 0.65, 0.5, 1.],
                    [0., 0.95, 0.],
                    upright,
                );
                add(
                    bevel([0.65, 1.45, 0.08]),
                    Finish::Walnut,
                    wood,
                    [0., 0.725, 1.04],
                    upright,
                );
                add(
                    bevel([0.32, 1.2, 0.32]),
                    Finish::Stone,
                    dark,
                    [1., 2.32, -0.52],
                    upright,
                );
                for side in [-1., 1.] {
                    let a: f64 = -side * 0.235;
                    add(
                        bevel([1.99, 0.16, 2.5]),
                        Finish::Walnut,
                        [0.42, 0.12, 0.09, 1.],
                        [side * 0.85, 2.26, 0.],
                        [0., 0., a.sin(), a.cos()],
                    );
                    add(
                        bevel([0.78, 0.89, 0.08]),
                        Finish::Walnut,
                        wood,
                        [side, 1., 1.04],
                        upright,
                    );
                    for pane in [-1., 1.] {
                        add(
                            bevel([0.29, 0.73, 0.04]),
                            Finish::Porcelain,
                            glow,
                            [side + pane * 0.17, 1., 1.1],
                            upright,
                        );
                    }
                }
            }
            Prop::Pine => {
                add(
                    cyl(0.085, 0.16, 2.),
                    Finish::Walnut,
                    wood,
                    [0., 1., 0.],
                    upright,
                );
                for i in 0..5 {
                    let t = i as f64;
                    add(
                        cyl(0.025, 0.95 - t * 0.145, 1.48 - t * 0.11),
                        Finish::Fabric,
                        [0.07, 0.23 + 0.036 * i as f32, 0.19, 1.],
                        [0., 1.25 + t * 0.48, 0.],
                        upright,
                    );
                }
            }
            Prop::Car => {
                add(
                    bevel([3.5, 0.65, 1.5]),
                    Finish::Steel,
                    [0.76, 0.12, 0.065, 1.],
                    [0., 0.66, 0.],
                    upright,
                );
                add(
                    bevel([1.98, 0.69, 1.34]),
                    Finish::Steel,
                    dark,
                    [-0.17, 1.21, 0.],
                    upright,
                );
                add(
                    bevel([1.96, 0.095, 1.36]),
                    Finish::Steel,
                    [0.76, 0.12, 0.065, 1.],
                    [-0.17, 1.57, 0.],
                    upright,
                );
                for s in [-1., 1.] {
                    for x in [-0.64, 0.30] {
                        add(
                            bevel([0.84, 0.44, 0.03]),
                            Finish::Porcelain,
                            [0.28, 0.46, 0.56, 1.],
                            [x, 1.23, s * 0.678],
                            upright,
                        );
                        add(
                            bevel([0.17, 0.04, 0.038]),
                            Finish::Steel,
                            [0.8, 0.82, 0.85, 1.],
                            [x - 0.24, 0.84, s * 0.76],
                            upright,
                        );
                    }
                    add(
                        bevel([0.09, 0.18, 0.33]),
                        Finish::Porcelain,
                        glow,
                        [1.76, 0.74, s * 0.48],
                        upright,
                    );
                    for x in [-1.1, 1.1] {
                        let q = [0.5_f64.sqrt(), 0., 0., 0.5_f64.sqrt()];
                        add(
                            cyl(0.37, 0.37, 0.21),
                            Finish::Leather,
                            dark,
                            [x, 0.37, s * 0.72],
                            q,
                        );
                        add(
                            cyl(0.20, 0.20, 0.045),
                            Finish::Porcelain,
                            [0.64, 0.65, 0.7, 1.],
                            [x, 0.37, s * 0.84],
                            q,
                        );
                    }
                }
            }
            Prop::StreetLamp => {
                add(
                    cyl(0.05, 0.095, 2.6),
                    Finish::Steel,
                    dark,
                    [0., 1.3, 0.],
                    upright,
                );
                add(
                    cyl(0.23, 0.15, 0.42),
                    Finish::Porcelain,
                    glow,
                    [0., 2.81, 0.],
                    upright,
                );
                add(
                    cyl(0.04, 0.32, 0.21),
                    Finish::Steel,
                    dark,
                    [0., 3.125, 0.],
                    upright,
                );
            }
        }
        for (i, (shape, finish, tint, p, q)) in parts.into_iter().enumerate() {
            let name = format!("{id}-{i}");
            if self.0.objects.iter().any(|x| x.id == name) {
                return Err("duplicate prop".into());
            }
            let mut mat = finish.material(&name);
            if let Some(pbr) = &mut mat.pbr {
                pbr.bump_strength = 0.;
            }
            mat.base_rgba = tint;
            if tint == glow
                && let Some(pbr) = &mut mat.pbr
            {
                pbr.emissive_rgb = [1., 0.45, 0.08];
            }
            // Instance identical geometry and surface records across the whole set.
            let mesh = if let Some(existing) = self.0.meshes.iter().find(|m| m.source == shape) {
                existing.id.clone()
            } else {
                self.0.meshes.push(Mesh3d {
                    id: name.clone(),
                    source: shape,
                });
                name.clone()
            };
            let material = if let Some(existing) = self.0.materials.iter().find(|m| {
                mat.id = m.id.clone();
                **m == mat
            }) {
                existing.id.clone()
            } else {
                mat.id = name.clone();
                self.0.materials.push(mat);
                name.clone()
            };
            self.0.objects.push(Object3d {
                id: name,
                mesh,
                material,
                transform: Transform3d {
                    translation: std::array::from_fn(|k| origin[k] + scale * p[k]),
                    scale: [scale; 3],
                    rotation_xyzw: q,
                },
                animations: TransformAnimation3d {
                    translation: vec![],
                    rotation: vec![],
                    scale: vec![],
                },
                casts_shadow: true,
                receives_shadow: true,
            });
        }
        Ok(self)
    }
}

#[derive(Clone, Copy)]
pub struct ActingKey {
    pub frame: u32,
    pub blink: f64,
    pub smile: f64,
    pub jaw: f64,
    pub grip: f64,
}

pub struct HeldItem<'a> {
    pub arm: crate::Arm,
    pub handle: [f64; 2],
    pub degrees: &'a [f64],
    pub layers: Vec<Layer>,
}

#[derive(Clone, Copy)]
pub struct LookKey {
    pub frame: u32,
    pub gaze: [f64; 2],
    pub brows: [f64; 2],
}

pub struct Performance<'a> {
    pub look: &'a [LookKey],
    pub hair: Color,
    pub item: Option<HeldItem<'a>>,
}

pub fn dress(
    film: Film,
    height: f64,
    poses: &[BodyKey],
    acting: &[ActingKey],
    coat: Color,
    skin: Color,
) -> Result<Film, String> {
    cast(film, height, poses, acting, coat, skin, None)
}

#[derive(Clone, Copy, PartialEq)]
enum Framing {
    Full,
    Portrait,
}

impl Performance<'_> {
    pub fn perform(
        self,
        film: Film,
        height: f64,
        poses: &[BodyKey],
        acting: &[ActingKey],
        coat: Color,
        skin: Color,
    ) -> Result<Film, String> {
        self.validate_look(film.duration_frames)?;
        cast(
            film,
            height,
            poses,
            acting,
            coat,
            skin,
            Some((self, Framing::Full)),
        )
    }

    /// Head and shoulders with the same head-space timing as a full performance.
    pub fn portrait(
        self,
        film: Film,
        height: f64,
        poses: &[BodyKey],
        acting: &[ActingKey],
        coat: Color,
        skin: Color,
    ) -> Result<Film, String> {
        if self.item.is_some() {
            return Err("a portrait omits hands, use perform for held props".into());
        }
        self.validate_look(film.duration_frames)?;
        cast(
            film,
            height,
            poses,
            acting,
            coat,
            skin,
            Some((self, Framing::Portrait)),
        )
    }

    fn validate_look(&self, duration: u32) -> Result<(), String> {
        if self.look.is_empty()
            || self.look.windows(2).any(|w| w[0].frame >= w[1].frame)
            || self.look.iter().any(|k| {
                k.frame >= duration
                    || k.gaze
                        .iter()
                        .chain(&k.brows)
                        .any(|v| !(-1.0..=1.).contains(v))
            })
        {
            return Err(
                "expected ordered look keys in the film with gaze and brow weights in [-1,1]"
                    .into(),
            );
        }
        if self
            .item
            .as_ref()
            .is_some_and(|item| item.layers.is_empty())
        {
            return Err("a held item requires artwork".into());
        }
        Ok(())
    }
}

fn cast(
    film: Film,
    height: f64,
    poses: &[BodyKey],
    acting: &[ActingKey],
    coat: Color,
    skin: Color,
    framing: Option<(Performance<'_>, Framing)>,
) -> Result<Film, String> {
    let portrait = matches!(&framing, Some((_, Framing::Portrait)));
    let mut performance = framing.map(|(actor, _)| actor);
    if acting.is_empty()
        || acting.windows(2).any(|k| k[0].frame >= k[1].frame)
        || acting.iter().any(|a| {
            [a.blink, a.smile, a.jaw, a.grip]
                .iter()
                .any(|x| !(0.0..=1.).contains(x))
        })
    {
        return Err("expected ordered acting keys with unit weights".into());
    }
    let mut held = performance.as_mut().and_then(|p| p.item.take());
    let rig = match &held {
        Some(item) => {
            crate::dynamics::carrying_rig(height, poses, item.arm, item.handle, item.degrees)?
        }
        None => body_rig(height, poses)?,
    };
    let mut film = film.rig(rig);
    let mut foreground = Vec::new();
    let ink = Color::rgb(0.1, 0.11, 0.16);
    let track = |prop: &str, f: &dyn Fn(&ActingKey) -> f64| {
        Animation::linear(prop, acting.iter().map(|k| (k.frame, f(k))))
    };
    for side in ["left", "right"].into_iter().filter(|_| !portrait) {
        let carrying = held.as_ref().is_some_and(|item| {
            matches!(
                (item.arm, side),
                (crate::Arm::Left, "left") | (crate::Arm::Right, "right")
            )
        });
        let mut arm_start = film.layers.len();
        for (joint, len, w, c) in [
            ("thigh", 0.245, 0.085, ink),
            ("shin", 0.235, 0.065, ink),
            ("foot", 0.11, 0.049, coat),
            ("arm", 0.18, 0.065, coat),
            ("forearm", 0.15, 0.049, coat),
        ] {
            let id = format!("{side}-{joint}");
            if joint == "arm" {
                arm_start = film.layers.len();
            }
            if joint == "foot" && performance.is_some() {
                // The sole covers the rounded shin cap and stays flat as the leg bends.
                let mirror = if side == "left" { -1. } else { 1. };
                let boot = crate::design::Pen::default()
                    .start([-34., -22.])
                    .line([30., -22.])
                    .curve([44., -2.], [101., -12.], [108., 12.])
                    .line([108., 34.])
                    .line([-34., 34.])
                    .close()
                    .transform(|[x, y]| [x * height * mirror / 1000., y * height / 1000.]);
                film = film.add(
                    boot.draw(&id, Color::rgb(0.065, 0.042, 0.064), true, None)
                        .attached(&id),
                );
                continue;
            }
            film = film.add(
                Layer::rounded_rect(
                    &id,
                    -w * 0.5 * height,
                    -w * height / 2.,
                    (len + w) * height,
                    w * height,
                    w * height * 0.49,
                    c,
                )
                .attached(&id),
            );
        }
        let hand = format!("{side}-hand");
        if performance.is_some() {
            let cuff = format!("{side}-forearm");
            film = film.add(
                Layer::rounded_rect(
                    format!("{side}-cuff"),
                    0.104 * height,
                    -0.026 * height,
                    0.022 * height,
                    0.052 * height,
                    0.004 * height,
                    Color::rgba(0., 0., 0., 0.26),
                )
                .attached(cuff),
            );
        }
        film = film.add(Layer::circle(&hand, 0., 0., height * 0.028, skin).attached(&hand));
        // Stack the prop between palm and fingers, with the active arm in front of the coat.
        if carrying && let Some(item) = held.take() {
            for layer in item.layers {
                film = film.add(layer.attached("held-item"));
            }
        }
        if !carrying && performance.is_some() {
            // A relaxed free hand follows the forearm. Its curl is independent of the prop grip.
            let hand_tip = crate::design::Pen::default()
                .start([0., -24.])
                .curve([22., -28.], [34., -25.], [44., -19.])
                .curve([53., -15.], [53., -9.], [46., -8.])
                .curve([61., -7.], [60., 1.], [50., 2.])
                .curve([57., 5.], [53., 12.], [44., 12.])
                .curve([48., 19.], [37., 22.], [24., 20.])
                .line([9., 17.])
                .curve([14., 24.], [23., 27.], [17., 32.])
                .curve([10., 35.], [-9., 26.], [-12., 16.])
                .close()
                .transform(|[x, y]| {
                    [
                        x * height / 1000.,
                        y * height / 1000. * if side == "left" { -1. } else { 1. },
                    ]
                });
            film = film.add(
                hand_tip
                    .draw(&format!("{side}-relaxed"), skin, true, None)
                    .attached(&hand),
            );
            continue;
        }
        for finger in 0..5 {
            if carrying {
                // Fingers wrap from the near edge. The thumb crosses the grip diagonally.
                let thumb = finger == 0;
                let y = if thumb {
                    0.017
                } else {
                    (finger as f64 - 2.8) * 0.009
                };
                let w = if thumb {
                    0.034
                } else {
                    [0., 0.022, 0.026, 0.024, 0.019][finger]
                };
                film = film.add(
                    Layer::rounded_rect(
                        format!("{side}-finger-{finger}"),
                        (if side == "left" { 0.010 - w } else { -0.010 }) * height,
                        y * height,
                        w * height,
                        0.008 * height,
                        0.0039 * height,
                        skin,
                    )
                    .animate(track("rotation_degrees", &|k| {
                        if thumb {
                            (if side == "left" { -1. } else { 1. }) * (15. + k.grip * 25.)
                        } else {
                            (finger as f64 - 2.) * 6. * (1. - k.grip)
                        }
                    }))
                    .animate(track("scale_x", &|k| 1.4 - 0.4 * k.grip))
                    .attached(&hand),
                );
                continue;
            }
            let angle = (finger as f64 - 2.) * 12.;
            film = film.add(
                Layer::rounded_rect(
                    format!("{side}-finger-{finger}"),
                    0.,
                    (finger as f64 - 2.) * height * 0.009,
                    0.057 * height,
                    0.009 * height,
                    0.004 * height,
                    skin,
                )
                .animate(track("rotation_degrees", &|k| {
                    angle + k.grip * if finger == 0 { 75. } else { -65. }
                }))
                .animate(track("scale_x", &|k| 1. - 0.6 * k.grip))
                .attached(&hand),
            );
        }
        if carrying {
            foreground = film.layers.split_off(arm_start);
        }
    }
    if portrait {
        use crate::design::Pen;
        // The bust is drawn behind the face. Taper the neck into the collar,
        // shade the jaw and give each ear an outer rim and a recessed fold.
        let scaled = |path: Pen| path.transform(|p| p.map(|v| v * height / 1000.));
        let shade = Color::rgba(0.26, 0.06, 0.02, 0.23);
        let neck = Pen::default()
            .start([-32., -77.])
            .line([32., -77.])
            .curve([26., -44.], [27., -34.], [51., -27.])
            .line([0., 20.])
            .line([-51., -27.])
            .curve([-27., -34.], [-26., -44.], [-32., -77.])
            .close();
        film = film.add(
            scaled(neck)
                .draw("neck", skin, true, None)
                .attached("chest"),
        );
        let shadow = Pen::default()
            .start([-30., -65.])
            .line([30., -65.])
            .line([29., -44.])
            .curve([9., -36.], [-11., -37.], [-29., -45.])
            .close();
        film = film.add(
            scaled(shadow)
                .draw("chin-shadow", shade, true, None)
                .attached("chest"),
        );
        for side in [-1., 1.] {
            let mirror = |path: Pen| scaled(path.transform(|[x, y]| [x * side, y]));
            let ear = Pen::default()
                .start([79., -6.])
                .curve([101., -18.], [100., 9.], [90., 19.])
                .curve([84., 25.], [77., 18.], [76., 11.])
                .close();
            let fold = Pen::default()
                .start([84., 3.])
                .curve([92., -9.], [98., 4.], [87., 13.])
                .curve([91., 6.], [87., 4.], [84., 8.])
                .close();
            for (path, id, tint) in [(ear, "ear", skin), (fold, "ear-fold", shade)] {
                film = film.add(
                    mirror(path)
                        .draw(&format!("{id}-{side}"), tint, true, None)
                        .attached("head"),
                );
            }
        }
    } else if performance.is_some() {
        film = film.add(
            Layer::rounded_rect(
                "neck",
                -0.031 * height,
                -0.08 * height,
                0.062 * height,
                0.12 * height,
                0.02 * height,
                skin,
            )
            .attached("chest"),
        );
        for side in [-1., 1.] {
            film = film.add(
                Layer::circle(
                    format!("ear-{side}"),
                    side * 0.082 * height,
                    0.006 * height,
                    0.014 * height,
                    skin,
                )
                .attached("head"),
            );
        }
    }
    film = film
        .add(
            Layer::rounded_rect(
                "coat",
                if portrait { -0.15 } else { -0.11 } * height,
                -0.035 * height,
                if portrait { 0.30 } else { 0.22 } * height,
                if portrait { 0.24 } else { 0.39 } * height,
                0.045 * height,
                coat,
            )
            .attached("chest"),
        )
        .add(Layer::circle("face", 0., 0., 0.085 * height, skin).attached("head"));
    if let Some(p) = &performance {
        use crate::design::Pen;
        let ivory = Color::rgb(0.97, 0.88, 0.68);
        let seam = Color::rgba(0., 0., 0., 0.28);
        let cut = |path: Pen, id: &str, tint: Color, bone: &str| {
            path.transform(|q| q.map(|v| v * height / 1000.))
                .draw(id, tint, true, None)
                .attached(bone)
        };
        film = film
            .add(cut(
                Pen::default()
                    .start([-46., -35.])
                    .line([0., 33.])
                    .line([46., -35.])
                    .close(),
                "shirt",
                ivory,
                "chest",
            ))
            .add(cut(
                Pen::default()
                    .start([-76., -33.])
                    .line([-42., -35.])
                    .line([0., 32.])
                    .line([42., -35.])
                    .line([76., -33.])
                    .line([50., -2.])
                    .line([63., 6.])
                    .line([0., 88.])
                    .line([-63., 6.])
                    .line([-50., -2.])
                    .close(),
                "lapel",
                seam,
                "chest",
            ))
            .add(cut(
                Pen::default()
                    .start([0., -2.])
                    .line([-5., 14.])
                    .line([6., 14.])
                    .close(),
                "nose",
                Color::rgba(0.25, 0.05, 0., 0.32),
                "head",
            ))
            .add(
                Layer::rect(
                    "placket",
                    -0.002 * height,
                    0.087 * height,
                    0.004 * height,
                    if portrait { 0.095 } else { 0.265 } * height,
                    seam,
                )
                .attached("chest"),
            );
        for j in 0..if portrait { 1 } else { 4 } {
            film = film.add(
                Layer::circle(
                    format!("button-{j}"),
                    0.014 * height,
                    (0.112 + j as f64 * 0.064) * height,
                    0.005 * height,
                    ivory,
                )
                .attached("chest"),
            );
        }
        // A swept fringe with two locks, drawn relative to the head pivot.
        let hair = Pen::default()
            .start([-82., 20.])
            .curve([-115., -110.], [-14., -94.], [16., -90.])
            .curve([50., -110.], [102., -62.], [82., 15.])
            .line([67., -23.])
            .line([60., -16.])
            .line([45., -53.])
            .curve([28., -48.], [6., -42.], [-25., -41.])
            .line([-11., -55.])
            .curve([-62., -55.], [-71., -45.], [-82., 20.])
            .close()
            .transform(|pt| pt.map(|x| x * height / 1000.));
        film = film.add(hair.draw("fringe", p.hair, true, None).attached("head"));
    }
    for (i, sign) in [-1., 1.].into_iter().enumerate() {
        let mut pupil = Layer::circle(
            format!("eye-{i}"),
            sign * 0.033 * height,
            -0.008 * height,
            0.009 * height,
            ink,
        );
        if let Some(p) = &performance {
            let x = sign * 0.033;
            let look = |prop: &str, f: &dyn Fn(&LookKey) -> f64| {
                Animation::linear(prop, p.look.iter().map(|k| (k.frame, height * f(k))))
            };
            film = film
                .add(
                    Layer::circle(
                        format!("sclera-{i}"),
                        height * x,
                        -0.008 * height,
                        0.018 * height,
                        Color::rgb(1., 0.98, 0.92),
                    )
                    .animate(track("scale_y", &|k| 1. - 0.95 * k.blink))
                    .attached("head"),
                )
                .add(
                    Layer::rounded_rect(
                        format!("lid-{i}"),
                        (x - 0.018) * height,
                        -0.010 * height,
                        0.036 * height,
                        0.004 * height,
                        0.002 * height,
                        ink,
                    )
                    .animate(track("opacity", &|k| k.blink))
                    .attached("head"),
                )
                .add(
                    Layer::rounded_rect(
                        format!("brow-{i}"),
                        (x - 0.019) * height,
                        -0.037 * height,
                        0.038 * height,
                        0.005 * height,
                        0.002 * height,
                        p.hair,
                    )
                    // At maximum frown the bottom stays above the open eye
                    // (-0.028 vs -0.026) even when the head turns.
                    .animate(look("y", &|k| -0.037 - 0.004 * k.brows[i]))
                    .attached("head"),
                );
            pupil = pupil
                .animate(track("opacity", &|k| 1. - k.blink))
                .animate(look("x", &|k| x + 0.007 * k.gaze[0]))
                .animate(look("y", &|k| -0.008 + 0.005 * k.gaze[1]));
        }
        film = film.add(
            pupil
                .animate(track("scale_y", &|k| 1. - 0.95 * k.blink))
                .attached("head"),
        );
        if let Some(p) = &performance {
            // Keep the glint bound to the pupil, including the blink envelope.
            film = film.add(
                Layer::circle(
                    format!("glint-{i}"),
                    0.,
                    0.,
                    0.0026 * height,
                    Color::rgb(1., 1., 1.),
                )
                .animate(Animation::linear(
                    "x",
                    p.look
                        .iter()
                        .map(|k| (k.frame, height * (sign * 0.033 + 0.007 * k.gaze[0] - 0.003))),
                ))
                .animate(Animation::linear(
                    "y",
                    p.look
                        .iter()
                        .map(|k| (k.frame, height * (-0.011 + 0.005 * k.gaze[1]))),
                ))
                .animate(track("opacity", &|k| 1. - k.blink))
                .attached("head"),
            );
        }
        if performance.is_none() {
            film = film.add(
                Layer::circle(
                    format!("lip-{i}"),
                    sign * 0.019 * height,
                    0.032 * height,
                    0.004 * height,
                    ink,
                )
                .animate(track("y", &|k| (0.032 - 0.009 * k.smile) * height))
                .attached("head"),
            );
        }
    }
    if performance.is_some() {
        // A single closed lip contour prevents floating mouth corners during a smile.
        let lip = |lift: f64| {
            crate::design::Pen::default()
                .start([-20., 32. - lift])
                .curve(
                    [-16., 29. + lift * 0.65],
                    [16., 29. + lift * 0.65],
                    [20., 32. - lift],
                )
                .curve([19., 36. + lift], [-19., 36. + lift], [-20., 32. - lift])
                .close()
                .transform(|pt| pt.map(|v| v * height / 1000.))
        };
        let keys: Vec<_> = acting.iter().map(|k| (k.frame, k.smile)).collect();
        film = film.add(
            lip(0.)
                .morph(lip(10.), "lips", ink, &keys)?
                .attached("head"),
        );
    }
    film = film.add(
        Layer::circle("mouth", 0., 0.032 * height, 0.018 * height, ink)
            .animate(track("scale_y", &|k| {
                if performance.is_some() {
                    0.01 + 0.99 * k.jaw
                } else {
                    0.14 + 0.86 * k.jaw
                }
            }))
            .animate(track("scale_x", &|k| 1. + 0.32 * k.smile))
            .attached("head"),
    );
    film.layers.extend(foreground);
    Ok(film)
}

/// Drive one actor from a full-duration PCM16 speaker stem on the scene clock.
/// Preserve simultaneous speech in separate stems and reset release at line gaps.
pub fn speaker_dialogue(
    scene: &rve_scene::Scene,
    stem: impl AsRef<std::path::Path>,
    track_ids: &[&str],
    acting: &[ActingKey],
    gate: f64,
    peak: f64,
) -> Result<Vec<ActingKey>, String> {
    let audio = scene
        .audio
        .as_ref()
        .ok_or("expected a scene audio timeline")?;
    if !(1..=1_000_000).contains(&scene.duration_frames)
        || track_ids.is_empty()
        || track_ids.len() > audio.tracks.len()
    {
        return Err("expected speaker tracks and 1..=1000000 frames".into());
    }
    let mut remaining = track_ids
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    if remaining.len() != track_ids.len() {
        return Err("duplicate speaker track".into());
    }
    // Use boundary deltas instead of expanding every overlapping take.
    let mut edges = vec![0i64; scene.duration_frames as usize + 1];
    for track in &audio.tracks {
        if remaining.remove(track.id.as_str()) {
            if track.start_frame >= track.end_frame || track.end_frame > scene.duration_frames {
                return Err("speaker track outside scene".into());
            }
            edges[track.start_frame as usize] += 1;
            edges[track.end_frame as usize] -= 1;
        }
    }
    if let Some(id) = remaining.first() {
        return Err(format!("unknown speaker track: {id}"));
    }
    let mut wav = hound::WavReader::open(stem).map_err(|e| e.to_string())?;
    let spec = wav.spec();
    if spec.sample_format != hound::SampleFormat::Int
        || spec.bits_per_sample != 16
        || spec.sample_rate != audio.sample_rate
        || spec.channels != audio.channels
        || spec.channels == 0
        || u64::from(wav.duration()) != audio.total_samples(scene.fps, scene.duration_frames)?
    {
        return Err("expected a full-length PCM16 stem matching scene rate and channels".into());
    }
    let mut envelope = crate::AudioEnvelope {
        fps_numerator: scene.fps.numerator,
        fps_denominator: scene.fps.denominator,
        duration_frames: scene.duration_frames as u32,
        rms: Vec::with_capacity(scene.duration_frames as usize),
    };
    let mut samples = wav.samples::<i16>();
    let (mut active, mut cursor) = (0, 0);
    for (frame, edge) in edges
        .iter_mut()
        .take(scene.duration_frames as usize)
        .enumerate()
    {
        active += *edge;
        *edge = active;
        let end = scene
            .fps
            .frame_ticks_floor(frame as u64 + 1, spec.sample_rate)
            .map_err(|e| e.to_string())?;
        let count = (end - cursor) * u64::from(spec.channels);
        let mut energy = 0.;
        // Stream squared sample energy so out-of-phase stereo cannot close the jaw.
        for _ in 0..count {
            let sample = samples
                .next()
                .ok_or("short speaker stem")?
                .map_err(|e| e.to_string())?;
            if active == 0 && sample != 0 {
                return Err(format!(
                    "unexpected audio outside speaker tracks at frame {frame}"
                ));
            }
            energy += (f64::from(sample) / 32768.).powi(2);
        }
        envelope.rms.push((energy / count.max(1) as f64).sqrt());
        cursor = end;
    }
    dialogue_inner(&envelope, acting, gate, peak, Some(&edges))
}

// Speech amplitude opens the jaw without discarding hand or brow acting.
pub fn dialogue(
    envelope: &crate::AudioEnvelope,
    acting: &[ActingKey],
    gate: f64,
    peak: f64,
) -> Result<Vec<ActingKey>, String> {
    dialogue_inner(envelope, acting, gate, peak, None)
}

fn dialogue_inner(
    envelope: &crate::AudioEnvelope,
    acting: &[ActingKey],
    gate: f64,
    peak: f64,
    active: Option<&[i64]>,
) -> Result<Vec<ActingKey>, String> {
    if !gate.is_finite()
        || !peak.is_finite()
        || gate < 0.
        || gate >= peak
        || envelope.rms.is_empty()
        || envelope.rms.len() != envelope.duration_frames as usize
        || envelope.rms.iter().any(|x| !x.is_finite() || *x < 0.)
        || acting.is_empty()
        || acting.windows(2).any(|p| p[0].frame >= p[1].frame)
        || acting
            .last()
            .is_some_and(|k| k.frame >= envelope.duration_frames)
    {
        return Err("invalid speech envelope or cues".into());
    }
    let mut jaw = 0.;
    Ok(envelope
        .rms
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let frame = i as u32;
            let b = acting
                .partition_point(|k| k.frame < frame)
                .min(acting.len() - 1);
            let a = acting[b.saturating_sub(1)];
            let b = acting[b];
            let t =
                (frame.saturating_sub(a.frame) as f64 / (b.frame - a.frame).max(1) as f64).min(1.);
            let mix = |x: f64, y: f64| x + (y - x) * t;
            let target = ((x - gate) / (peak - gate)).clamp(0., 1.);
            if active.is_some_and(|a| a[i] == 0) {
                jaw = 0.;
            } else {
                jaw += (target - jaw) * if target > jaw { 0.85 } else { 0.55 };
            }
            ActingKey {
                frame,
                jaw,
                blink: mix(a.blink, b.blink),
                smile: mix(a.smile, b.smile),
                grip: mix(a.grip, b.grip),
            }
        })
        .collect())
}

impl Film {
    /// Turn a standard performer toward the other speaker and switch to a rear view on cuts.
    pub fn dialogue_facing(mut self, turn: f64, rear: &[(u32, u32)]) -> Result<Self, String> {
        if !(-1.0..=1.0).contains(&turn)
            || rear
                .iter()
                .any(|&(a, b)| a >= b || b > self.duration_frames)
            || rear.windows(2).any(|p| p[0].1 >= p[1].0)
            || self
                .layers
                .iter()
                .any(|l| matches!(l.id.as_str(), "rear-collar" | "rear-hair"))
        {
            return Err("expected a turn in [-1,1] and ordered, separated rear holds".into());
        }
        let get = |id: &str| {
            self.layers
                .iter()
                .find(|l| l.id == id)
                .ok_or_else(|| format!("expected standard performance layer {id}"))
        };
        let crate::Content::Circle { radius } = get("face")?.content else {
            return Err("turn the standard face before redrawing it".into());
        };
        let h = radius / 0.085;
        let hair = get("fringe")?.color;
        get("lapel")?;
        // Keep the original gaze, glint and blink tracks in the same head space.
        let visibility = |back: bool| {
            let mut keys = Vec::new();
            let mut push = |frame, visible: bool| {
                keys.push(crate::Keyframe::with_easing(
                    frame,
                    if visible { 1. } else { 0. },
                    crate::Easing::Step,
                ))
            };
            if rear.first().is_none_or(|r| r.0 > 0) {
                push(0, !back);
            }
            for &(a, b) in rear {
                push(a, back);
                if b < self.duration_frames {
                    push(b, !back);
                }
            }
            Animation::new("opacity", keys)
        };
        for l in &mut self.layers {
            let id = l.id.as_str();
            // Other artwork, including carried props, may share a name prefix.
            let front = matches!(
                id,
                "shirt" | "lapel" | "placket" | "button-0" | "button-1" | "button-2" | "button-3"
            );
            let (shift, scale) = if front {
                if !rear.is_empty() {
                    l.animations.push(visibility(false));
                }
                (turn * 0.038, 1. - 0.24 * turn.abs())
            } else if matches!(
                id.split_once('-'),
                Some(("eye" | "glint" | "sclera" | "brow" | "lid", "0" | "1"))
            ) {
                (turn * 0.030, 1. - 0.22 * turn.abs())
            } else if id == "nose" {
                (turn * 0.052, 1.)
            } else if matches!(id, "mouth" | "lips") {
                (turn * 0.036, 1.)
            } else {
                continue;
            };
            l.x = l.x * scale + h * shift;
            l.scale_x *= scale;
            for track in &mut l.animations {
                if track.property == "x" {
                    for key in &mut track.keyframes {
                        key.value = key.value * scale + h * shift;
                    }
                }
            }
        }
        if !rear.is_empty() {
            // Paint the back collar below the hair, without covering the listener's hands.
            let at = self
                .layers
                .iter()
                .position(|l| l.id == "mouth")
                .ok_or("missing mouth")?
                + 1;
            self.layers.splice(
                at..at,
                [
                    Layer::rounded_rect(
                        "rear-collar",
                        -0.075 * h,
                        -0.038 * h,
                        0.15 * h,
                        0.028 * h,
                        0.010 * h,
                        Color::rgba(0., 0., 0., 0.24),
                    )
                    .attached("chest")
                    .animate(visibility(true)),
                    Layer::circle("rear-hair", 0., 0., 0.09 * h, hair)
                        .attached("head")
                        .animate(visibility(true)),
                ],
            );
        }
        Ok(self)
    }

    /// Replace local artwork at the same paint index, keeping the original bone.
    pub fn redraw(mut self, mut art: Layer) -> Result<Self, String> {
        let target = self
            .layers
            .iter_mut()
            .find(|l| l.id == art.id)
            .ok_or_else(|| format!("missing artwork {}", art.id))?;
        if art.attachment.is_some() {
            return Err("redraw inherits the original attachment".into());
        }
        art.attachment = target.attachment.take();
        *target = art;
        Ok(self)
    }

    /// Transfer one shared prop between two performers on the same stage.
    pub fn handoff(mut self, mut receiver: Film, frame: u32) -> Result<Self, String> {
        if frame == 0
            || frame >= self.duration_frames
            || self.duration_frames != receiver.duration_frames
        {
            return Err("handoff requires equal durations and an interior frame".into());
        }
        let held = |l: &Layer| l.attachment.as_ref().is_some_and(|a| a.bone == "held-item");
        // Inspect the actual solved wrists. Unreachable IK goals can differ from the authored marks.
        let inspect = |film: &Film| -> Result<Vec<_>, String> {
            if film.camera.is_some() {
                return Err("apply a shared camera after the handoff".into());
            }
            let scene = film.validated_scene()?;
            let tree = scene
                .evaluate_tree(frame.into())
                .map_err(|e| format!("{e:?}"))?;
            film.layers
                .iter()
                .filter(|l| held(l))
                .map(|l| {
                    if l.start_frame != 0 || ![0, film.duration_frames].contains(&l.end_frame) {
                        return Err(
                            "handoff owns the full visibility window of each prop layer".into()
                        );
                    }
                    let rig = tree
                        .layers
                        .iter()
                        .find(|v| v.layer.id == l.id)
                        .and_then(|v| v.rig)
                        .ok_or("missing prop transform")?;
                    Ok((l.to_json(film.duration_frames)?, rig.source))
                })
                .collect()
        };
        let a = inspect(&self)?;
        let b = inspect(&receiver)?;
        if a.is_empty() || a.len() != b.len() {
            return Err("both performers need the same prop".into());
        }
        // Check the origin and two independent axes to catch rotation and scale jumps.
        let extent = f64::from(self.width.max(self.height));
        for ((art, left), (other, right)) in a.iter().zip(&b) {
            if art != other
                || left.opacity != right.opacity
                || left.intentional_singular
                || right.intentional_singular
            {
                return Err("handoff artwork or opacity differs".into());
            }
            for (x, y) in [(0., 0.), (extent, 0.), (0., extent)] {
                let [ax, ay] = left.matrix.point(x, y);
                let [bx, by] = right.matrix.point(x, y);
                let gap = (ax - bx).hypot(ay - by);
                if !gap.is_finite() || gap > 0.25 {
                    return Err(format!(
                        "handoff misalignment at frame {frame}: {gap:.3} px"
                    ));
                }
            }
        }
        // Half-open windows ensure exactly one owner even at fractional shutter samples.
        for l in self.layers.iter_mut().filter(|l| held(l)) {
            l.end_frame = frame;
        }
        for l in receiver.layers.iter_mut().filter(|l| held(l)) {
            l.start_frame = frame;
        }
        // Avoid two full-size offscreen compositions when both actors use a common pose clock.
        if let (Some(a), Some(b)) = (&mut self.rig, &mut receiver.rig)
            && a.playback == b.playback
            && a.expressions.is_empty()
            && b.expressions.is_empty()
            && (self.width, self.height, self.fps)
                == (receiver.width, receiver.height, receiver.fps)
            && self.groups.is_empty()
            && receiver.groups.is_empty()
            && receiver.assets.is_empty()
            && self.audio.is_none()
            && receiver.audio.is_none()
            && a.poses.len() == b.poses.len()
            && a.poses.iter().zip(&b.poses).all(|(x, y)| x.id == y.id)
        {
            crate::merge_film_fonts(&mut self.fonts, &receiver.fonts, "handoff")?;
            let prefix = |s: &mut String| s.insert_str(0, "receiver-");
            for mut bone in b.bones.drain(..) {
                prefix(&mut bone.id);
                if let Some(parent) = &mut bone.parent {
                    prefix(parent);
                }
                a.bones.push(bone);
            }
            for (target, source) in a.poses.iter_mut().zip(&mut b.poses) {
                for mut delta in source.bones.drain(..) {
                    prefix(&mut delta.bone);
                    target.bones.push(delta);
                }
            }
            // Keep both sets of gripping fingers above the shared prop after the switch.
            let grip = a
                .bones
                .iter()
                .find(|b| b.id == "held-item")
                .and_then(|b| b.parent.as_deref());
            let mut fingers = Vec::new();
            if let Some(hand) = grip {
                let (front, back) = self.layers.into_iter().partition(|l| {
                    l.attachment.as_ref().is_some_and(|at| at.bone == hand)
                        && l.id.contains("-finger-")
                });
                self.layers = back;
                fingers = front;
            }
            let (mut art, remaining): (Vec<_>, Vec<_>) = self.layers.into_iter().partition(held);
            self.layers = remaining;
            for mut layer in receiver.layers {
                // Put both palms behind the paper throughout the contact hold.
                if held(&layer) {
                    self.layers.append(&mut art);
                }
                prefix(&mut layer.id);
                if let Some(binding) = &mut layer.attachment {
                    prefix(&mut binding.bone);
                }
                self.layers.push(layer);
            }
            self.layers.extend(fingers);
            self.validated_scene()?;
            return Ok(self);
        }
        Self::parallel([self, receiver])
    }
}
