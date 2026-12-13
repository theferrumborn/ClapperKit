//! Portrait study. Analytic cross sections, facial landmarks and hand-fitted lids.
use rve_compose::{
    prelude::*,
    scene::scene3d::*,
    surfaces::{noise, patch},
};
use std::{
    f64::consts::{PI, TAU},
    io::Write,
};
type P = [f64; 3];
fn g(x: f64, w: f64) -> f64 {
    (-(x / w).powi(2)).exp()
}
fn smooth(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}
fn blend(a: P, b: P, t: f64) -> P {
    std::array::from_fn(|i| a[i] + t * (b[i] - a[i]))
}
fn tint(a: P, t: f64) -> P {
    a.map(|x| x * t)
}
fn spline(keys: &[[f64; 4]], y: f64) -> P {
    let n = keys.len();
    let i = keys
        .partition_point(|k| k[0] < y)
        .saturating_sub(1)
        .min(n - 2);
    let [a, b, c, d] = [
        keys[i.saturating_sub(1)],
        keys[i],
        keys[i + 1],
        keys[(i + 2).min(n - 1)],
    ];
    let h = c[0] - b[0];
    let t = ((y - b[0]) / h).clamp(0., 1.);
    std::array::from_fn(|j| {
        let j = j + 1;
        let m = h * (c[j] - a[j]) / (c[0] - a[0]);
        let l = h * (d[j] - b[j]) / (d[0] - b[0]);
        b[j] + t * (m + t * (3. * (c[j] - b[j]) - 2. * m - l + t * (2. * (b[j] - c[j]) + m + l)))
    })
}
// Half breadth, anterior plane and occipital plane from chin to crown.
fn skull(y: f64) -> P {
    spline(
        &[
            [-1.17, 0.035, 0.67, 0.58],
            [-1.13, 0.23, 0.83, 0.27],
            [-1.02, 0.40, 0.91, -0.08],
            [-0.88, 0.555, 0.896, -0.38],
            [-0.70, 0.706, 0.92, -0.68],
            [-0.46, 0.764, 0.952, -0.92],
            [-0.16, 0.849, 0.935, -1.07],
            [0.04, 0.862, 0.911, -1.13],
            [0.19, 0.84, 0.906, -1.15],
            [0.36, 0.844, 0.938, -1.145],
            [0.68, 0.866, 0.911, -1.08],
            [0.95, 0.808, 0.81, -0.949],
            [1.19, 0.61, 0.60, -0.72],
            [1.34, 0.315, 0.285, -0.43],
            [1.385, 0.016, 0.01, -0.11],
        ],
        y,
    )
}
fn mouth(x: f64) -> f64 {
    -0.644 + 0.012 * g(x, 0.052) - 0.008 * g(x.abs() - 0.12, 0.06)
        + 0.018 * (x / (318.0 / 1000.0)).powi(2)
        + 0.012 * x
}
fn eyes(x: f64) -> f64 {
    0.145 + 0.074 * (x.abs() - 0.36) + 0.008 * x
}
fn planes(x: f64, y: f64) -> f64 {
    let a = x.abs();
    let h = y - eyes(x);
    let m = y - mouth(x);
    let q = |u: f64, v: f64, w: f64, t: f64| g(a - u, w) * g(y - v, t);
    // Zygoma, orbital recess, brow ridge and temporal hollow.
    let cheek = 0.058 * q(0.49, -0.116, 0.24, 0.2)
        - 0.025 * q(0.573, -0.454, 0.17, 0.2)
        - 0.038 * q(0.745, 0.236, 0.131, 0.226);
    let orbit = -0.103 * g(a - 0.362, 0.254) * g(h, 0.176)
        + 0.061 * g(a - 0.342, 0.28) * g(h - 0.209 + 0.32 * (a - 0.38).powi(2), 0.12)
        + 0.019 * g(a - 0.391, 0.193) * g(h + 0.101, 0.071)
        - 0.009 * q(0.171, 0.065, 0.068, 0.09);
    let nose_x = x + 0.009 * g(y + 0.15, 0.28);
    let [w, d, _] = spline(
        &[
            [-0.466, 0.07, 0., 0.],
            [-0.414, 0.046, 0.041, 0.],
            [-0.365, 0.079, 0.156, 0.],
            [-0.301, 0.13, 0.283, 0.],
            [-0.239, 0.125, 0.292, 0.],
            [-0.094, 0.114, 0.219, 0.],
            [0.08, 0.115, 0.152, 0.],
            [0.22, 0.127, 0.105, 0.],
            [0.362, 0.112, 0.036, 0.],
            [0.54, 0.122, 0., 0.],
        ],
        y,
    );
    let nose = d * g(nose_x, w)
        + 0.077 * g(nose_x, 0.19) * g(y + 0.093, 0.269)
        + 0.133 * q(0.152, -0.305, 0.066, 0.077)
        - 0.034 * q(0.224, -0.327, 0.035, 0.074)
        - 0.052 * g(a - 0.125, 0.041) * g(y + 0.361 - 0.18 * (a - 0.12), 0.018);
    let muzzle = 0.079 * q(0.0, -0.566, 0.32, 0.221) + 0.017 * q(0.044, -0.505, 0.027, 0.074)
        - 0.021 * g(a - 0.238 + 0.40 * (y + 0.42), 0.036) * g(y + 0.504, 0.145)
        - 0.020 * q(0.311, -0.64, 0.043, 0.05);
    let chin = 0.078 * q(0., -0.971, 0.26, 0.138) - 0.041 * q(0., -0.802, 0.177, 0.052);
    let lips = (0.044 * g(m - 0.038, 0.052) + 0.054 * g(m + 0.049, 0.049) - 0.026 * g(m, 0.012))
        * g(a, 0.245);
    cheek + orbit + nose + muzzle + chin + lips
}
fn depth(x: f64, y: f64) -> f64 {
    let [w, front, back] = skull(y);
    let t = (x / w).clamp(-1., 1.);
    let c = (1. - t * t).sqrt();
    let r = (front - back) * 0.5;
    front - r * (1. - c) * (0.49 + 0.51 * t.powi(4)) + planes(x, y) * smooth(0., 0.4, c)
}
fn skin(x: f64, y: f64, z: f64) -> P {
    let a = x.abs();
    let h = y - eyes(x);
    let mut c = [0.855, 0.605, 0.472];
    let n = noise([x * 98., y * 98., z * 98.], 993);
    let mottling = noise([x * 23., y * 23., z * 23.], 876);
    let bare = c;
    if z > 0.05 {
        let blush = 0.34 * g(a - 0.51, 0.215) * g(y + 0.147, 0.195)
            + 0.26 * g(x, 0.198) * g(y + 0.28, 0.118);
        c = blend(c, [0.81, 0.325, 0.293], blush);
        c = blend(
            c,
            [0.41, 0.195, 0.172],
            g(a - 0.355, 0.237) * (0.59 * g(h - 0.065, 0.101) + 0.33 * g(h + 0.084, 0.06)),
        );
        c = tint(
            c,
            1. - 0.27 * g(a - 0.167, 0.065) * g(y + 0.374, 0.042)
                - 0.25 * g(x, 0.21) * g(y + 0.791, 0.046),
        );
        // Very short facial hair follows the jaw and leaves the lips clear.
        let jaw = smooth(-0.42, -0.80, y + 0.43 * (0.42 - a))
            * smooth(0.058, 0.16, (y - mouth(x)).abs() + 0.7 * (a - 0.24).max(0.));
        let stache = g(y + 0.517, 0.058) * g(a - 0.145, 0.134);
        c = blend(
            c,
            [0.235, 0.195, 0.189],
            (jaw + 0.67 * stache) * (0.27 + 0.32 * n),
        );
    }
    c = blend(bare, c, smooth(0.05, 0.43, z));
    let hairline = 0.907
        - 0.090 * g(a - 0.539, 0.18)
        - 0.345 * smooth(0.52, 0.875, a)
        - 0.89 * smooth(0.62, -0.26, z);
    let hair = smooth(
        hairline - 0.056,
        hairline + 0.19 + 0.23 * smooth(0.67, 0.15, z),
        y + 0.045 * (n - 0.5),
    );
    c = blend(
        c,
        [0.12 + 0.118 * n, 0.085 + 0.086 * n, 0.076 + 0.066 * n],
        hair,
    );
    tint(c, 0.936 + 0.069 * n + 0.061 * mottling)
}
// Integrate a broad key against the same curved facial relief used for the mesh.
fn visibility([x, y, z]: P) -> f64 {
    if z < 0.24 || y > 0.54 || x > 0.56 {
        return 1.;
    }
    let mut shade = 0_f64;
    for i in 1..=23 {
        let t = 0.027 * i as f64;
        let a = x + t * 0.71;
        let b = y + t * 0.41;
        if b < -1.16 || a.abs() >= skull(b)[0] {
            continue;
        }
        let rise = (depth(a, b) - z - 0.009) / t;
        shade = shade.max(smooth(0.16, 1.30, rise));
    }
    1. - shade * 0.33 * smooth(0.24, 0.55, z) * smooth(0.54, 0.29, y) * smooth(0.56, 0.37, x)
}
fn add(
    studio: bool,
    stage: &mut Stage,
    id: &str,
    res: [usize; 2],
    rough: f32,
    f: impl Fn(f64, f64) -> (P, P),
) -> Result<(), String> {
    let mut mesh = patch(res, |u, v| f(u, v).0)?;
    if let MeshSource3d::Indexed { vertices, .. } = &mut mesh {
        for (i, p) in vertices.iter_mut().enumerate() {
            let u = (i % (res[0] + 1)) as f64 / res[0] as f64;
            let v = (i / (res[0] + 1)) as f64 / res[1] as f64;
            let [r, g, b] = tint(f(u, v).1, if studio { 1. } else { visibility(p.position) })
                .map(|c| c.clamp(0., 1.) as f32);
            p.color = [r, g, b, 1.];
        }
    }
    let mut mat = Finish::Porcelain.material(id);
    mat.base_rgba = [1.; 4];
    mat.cull = CullMode3d::None;
    let pbr = mat.pbr.as_mut().unwrap();
    pbr.roughness = rough;
    pbr.ior = 1.39;
    stage.0.meshes.push(Mesh3d {
        id: id.into(),
        source: mesh,
    });
    stage.0.materials.push(mat);
    stage.0.objects.push(Object3d {
        id: id.into(),
        mesh: id.into(),
        material: id.into(),
        transform: Transform3d {
            translation: [0.; 3],
            rotation_xyzw: [0., 0., 0., 1.],
            scale: [1.; 3],
        },
        animations: TransformAnimation3d {
            translation: vec![],
            rotation: vec![],
            scale: vec![],
        },
        casts_shadow: true,
        receives_shadow: true,
    });
    Ok(())
}
fn face(studio: bool, stage: &mut Stage) -> Result<(), String> {
    add(
        studio,
        stage,
        "head",
        if studio { [128, 108] } else { [152, 124] },
        0.68,
        |u, v| {
            let y = -1.17 + 2.555 * v;
            let [w, front, back] = skull(y);
            let s = 2. * u - 1.;
            let angle = 1.13 * s + 0.56 * s.powi(3) + (PI - 1.69) * s.powi(11);
            let x = w * angle.sin();
            let z = if angle.abs() <= PI / 2. {
                depth(x, y)
            } else {
                (front + back) * 0.5 + angle.cos() * (front - back) * 0.5
            };
            ([x, y, z], skin(x, y, z))
        },
    )?;
    add(studio, stage, "neck", [48, 18], 0.73, |u, v| {
        let a = TAU * (u - 0.5);
        let y = -2.1 + 1.72 * v;
        let w = 0.49 + 0.16 * (v - 0.55).powi(2) + 0.36 * (1. - v).powi(5);
        let x = w * a.sin();
        let z = -0.055
            + (0.526 + 0.14 * g(y + 1.83, 0.29)) * a.cos()
            + 0.064 * g(x.abs() - 0.325 - (y + 1.19) * 0.34, 0.068);
        (
            [x, y, z],
            tint([0.75, 0.485, 0.38], 0.46 + 0.5 * smooth(-0.94, -1.63, y)),
        )
    })?;
    add(studio, stage, "sweater", [48, 12], 0.93, |u, v| {
        let a = TAU * (u - 0.5);
        let w = 0.57 + 1.69 * (1. - v).powi(2);
        (
            [
                w * a.sin(),
                -2.4 + 0.88 * v - 0.16 * a.cos(),
                -0.047 + (0.71 + 0.48 * (1. - v)) * a.cos(),
            ],
            [0.086, 0.134, 0.153],
        )
    })?;
    for sign in [-1., 1.] {
        let side = if sign < 0. { "L" } else { "R" };
        add(
            studio,
            stage,
            &format!("ear-{side}"),
            [24, 20],
            0.67,
            |u, v| {
                let t = sign * (u - 0.5) * TAU;
                let b = (v - 0.5) * 3.11;
                let h = b.sin();
                let r = b.cos();
                let x = sign * (0.854 + 0.154 * t.sin() * r + 0.054 * h);
                let y = -0.046 + 0.335 * h;
                let d = (t.sin() * r).hypot(h);
                let fold = g(d - 0.80, 0.12);
                let z = 0.006 + 0.12 * t.cos() * r + 0.049 * fold + 0.042 * g(d - 0.44, 0.135)
                    - 0.044 * g(d, 0.33);
                (
                    [x, y, z],
                    tint([0.865, 0.515, 0.40], 0.68 + 0.28 * fold + 0.17 * d),
                )
            },
        )?;
        add(
            studio,
            stage,
            &format!("nostril-{side}"),
            [16, 4],
            0.88,
            |u, v| {
                let a = 0.071 + u * 0.111;
                let x = a * sign;
                let y = -0.365 + 0.021 * u + (v - 0.5) * 0.033 * (PI * u).sin().max(0.008);
                (
                    [x, y, depth(x, y) + 0.007],
                    blend(
                        [0.111, 0.042, 0.035],
                        [0.48, 0.201, 0.138],
                        (2. * v - 1.).abs(),
                    ),
                )
            },
        )?;
        eye(studio, stage, sign, side)?;
    }
    for top in [true, false] {
        add(
            studio,
            stage,
            if top { "upper-lip" } else { "lower-lip" },
            [48, 8],
            if top { 0.65 } else { 0.46 },
            |u, v| {
                let x = (u - 0.5) * 0.63;
                let r = x.abs() / 0.315;
                let t = if top { v } else { 1. - v };
                let width = if top {
                    0.076 + 0.019 * g(r - 0.24, 0.13) - 0.012 * g(r, 0.10)
                } else {
                    0.108
                };
                let h = width * (1. - r.powf(1.65)).max(0.003);
                let y = mouth(x) + if top { t * h } else { -t * h };
                let z = depth(x, y)
                    + 0.004
                    + (0.014 + 0.007 * (PI * t).sin()) * (1. - r * r) * (1. - t);
                let mut col = if top {
                    [0.654, 0.343, 0.277]
                } else {
                    [0.79, 0.449, 0.374]
                };
                col = blend([0.21, 0.061, 0.051], col, smooth(0., 0.24, t));
                col = blend(col, skin(x, y, z), smooth(0.68, 1., t));
                ([x, y, z], col)
            },
        )?;
    }
    Ok(())
}
fn eye(studio: bool, stage: &mut Stage, sign: f64, side: &str) -> Result<(), String> {
    // Both lids converge on the medial and lateral canthi.
    let margin = |u: f64, upper: bool| {
        let x = sign * (0.185 + 0.356 * u);
        let arc = (u * PI).sin().max(0.004).powf(0.79);
        let y = eyes(x)
            + if upper {
                0.060 * arc * (1.14 - 0.34 * u)
            } else {
                -0.041 * arc * (0.84 + 0.33 * u)
            };
        [x, y]
    };
    let cornea = |x: f64, y: f64| {
        let dx = x.abs() - 0.359;
        let dy = y - eyes(x);
        let globe = 0.862 - 1.62 * (dx * dx + dy * dy) - 0.32 * dx;
        let t = smooth(0.18, 0.085, dx.abs());
        depth(x, y) * (1. - t) + globe * t + 0.004
    };
    let along = |u: f64| if sign > 0. { u } else { 1. - u };
    add(
        studio,
        stage,
        &format!("gaze-{side}"),
        [58, 20],
        if studio { 0.19 } else { 0.29 },
        |u, v| {
            let u = along(u);
            let [x, y0] = margin(u, false);
            let y1 = margin(u, true)[1];
            let y = y0 + (y1 - y0) * v;
            let dx = x - 0.357 * sign + 0.002;
            let dy = y - eyes(x) - 0.009;
            let r = dx.hypot(dy) / 0.069;
            let angle = dy.atan2(dx);
            let ray = (0.5 + 0.25 * (angle * 37.).cos() + 0.25 * (angle * 51. + r * 3.).sin())
                * g(r - 0.67, 0.28);
            let iris = blend([0.045, 0.081, 0.066], [0.47, 0.52, 0.34], ray);
            let iris = blend(iris, [0.026, 0.025, 0.028], 1. - smooth(0.32, 0.40, r));
            let white = blend(
                [0.875, 0.821, 0.741],
                [0.62, 0.307, 0.25],
                smooth(0.31, 0.51, (u - 0.5).abs()),
            );
            let col = blend(iris, white, smooth(0.97, 1.06, r));
            let col = tint(
                col,
                0.97 - 0.44 * g(v - 1., 0.25) - 0.19 * g(v, 0.14) - 0.17 * g(u, 0.17),
            );
            let flash = if studio { 0. } else { 1. } * g(dx - 0.024, 0.009) * g(dy - 0.033, 0.009);
            (
                [x, y, cornea(x, y) + 0.006 * g(r, 0.85)],
                blend(col, [1.; 3], flash),
            )
        },
    )?;
    for upper in [false, true] {
        add(
            studio,
            stage,
            &format!("lid-{upper}-{side}"),
            [36, 10],
            0.61,
            |u, v| {
                let u = along(u);
                let t = if upper { v } else { 1. - v };
                let [a, b] = margin(u, upper);
                let x = a + sign * (u - 0.5) * 0.149 * t;
                let y = b + if upper { 0.138 * t } else { -0.121 * t };
                let dome = (PI * u).sin();
                let base = depth(x, y);
                let fade = smooth(0., 0.19, u.min(1. - u));
                let z = base
                    + (cornea(a, b) + 0.008 - depth(a, b)) * (1. - smooth(0., 0.96, t))
                    + dome
                        * (if upper {
                            0.009 * g(t - 0.21, 0.19) - 0.003 * g(t - 0.52, 0.09)
                        } else {
                            0.004 * g(t - 0.33, 0.25)
                        })
                    + 0.0015;
                // Tuck the outer rim under the face so grazing rays do not see a floating sheet.
                let z = if studio {
                    let join = smooth(0., 0.18, u.min(1. - u)) * smooth(0.97, 0.05, t);
                    let lid = if upper { 1. } else { smooth(0.55, 0., t) };
                    base - 0.001 + (z - base + 0.001) * join * lid
                } else {
                    z
                };
                let c = skin(x, y, z);
                let edge = if upper {
                    [0.105, 0.052, 0.043]
                } else {
                    [0.58, 0.279, 0.23]
                };
                let c = blend(
                    c,
                    edge,
                    (1. - smooth(0., if upper { 0.16 } else { 0.17 }, t)) * fade,
                );
                let shade = if studio && !upper {
                    1.
                } else if upper {
                    1. - 0.37 * g(t - 0.57, 0.082) * dome
                } else {
                    1. - 0.10 * g(t - 0.76, 0.12) * dome
                };
                ([x, y, z], tint(c, shade))
            },
        )?;
    }
    add(
        studio,
        stage,
        &format!("brow-{side}"),
        [52, 7],
        0.88,
        |u, v| {
            let u = along(u);
            let a = 0.109 + u * 0.545;
            let x = a * sign;
            let n = noise([u * 72., v * 4., sign], 43);
            let w = (1. - u).powf(0.57) * 0.093 * smooth(-0.02, 0.13, u) + 0.006;
            let y = 0.321 + 0.069 * (u * 2.94).sin() - 0.049 * u.powi(5)
                + 0.009 * sign
                + (v - 0.5) * w
                + 0.012 * (n - 0.5);
            let z = depth(x, y) + 0.005;
            let c = blend(
                skin(x, y, z),
                [0.113, 0.076, 0.055],
                (0.49 + 0.49 * n)
                    * smooth(0., 0.21, v.min(1. - v))
                    * smooth(0., 0.094, u)
                    * smooth(1., 0.93, u),
            );
            ([x, y, z], c)
        },
    )?;
    // Tapered individual brow hairs and lashes share a single material and draw.
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for i in 0..224 {
        let t = i as f64;
        let n = |k| noise([t, k, sign], 892);
        let lash = i >= 172;
        let u = if lash {
            0.09 + (t - 172.) / 59.
        } else {
            0.04 + 0.91 * n(1.)
        };
        let mut points = vec![];
        for j in 0..3 {
            let f = j as f64 * 0.5;
            let p = if lash {
                let [a, b] = margin(u, true);
                [
                    a + sign * f * (0.007 + 0.024 * u),
                    b + f * f * (0.006 + 0.016 * n(2.)),
                    cornea(a, b) + 0.011 + f * (0.017 + 0.014 * n(4.)),
                ]
            } else {
                let x = sign * (0.109 + u * 0.545 + f * (0.018 + 0.04 * u));
                let h = 0.321 + 0.069 * (u * 2.94).sin() - 0.049 * u.powi(5) + 0.009 * sign;
                let y = h
                    + (n(2.) - 0.61) * 0.076 * (1. - u).sqrt()
                    + f * (0.063 - 0.087 * u) * n(3.)
                    + 0.011 * (f * PI).sin();
                [x, y, depth(x, y) + 0.009]
            };
            points.push(p);
        }
        let offset = vertices.len() as u32;
        for (j, p) in points.into_iter().enumerate() {
            let w = 0.00165 * (1. - 0.451 * j as f64);
            for k in [-w, w] {
                let pos = if lash {
                    [p[0] + k, p[1], p[2]]
                } else {
                    [p[0], p[1] + k, p[2]]
                };
                vertices.push(Vertex3d {
                    position: pos,
                    normal: [0., 0., 1.],
                    color: [0.13, 0.088, 0.063, 1.],
                });
            }
        }
        for k in [offset, offset + 2] {
            triangles.extend([[k, k + 1, k + 2], [k + 2, k + 1, k + 3]]);
        }
    }
    let id = format!("fibers-{side}");
    let mut mat = Finish::Porcelain.material(&id);
    mat.cull = CullMode3d::None;
    mat.pbr.as_mut().unwrap().roughness = 1.;
    stage.0.materials.push(mat);
    stage.0.meshes.push(Mesh3d {
        id: id.clone(),
        source: MeshSource3d::Indexed {
            vertices,
            triangles,
        },
    });
    let mut obj = stage.0.objects.last().unwrap().clone();
    obj.id = id.clone();
    obj.material = id.clone();
    obj.mesh = id;
    stage.0.objects.push(obj);
    Ok(())
}
fn hair(stage: &mut Stage) -> Result<(), String> {
    // Follow the actual skull cross sections and sweep the parting sideways.
    let scalp = |a: f64, t: f64| {
        let edge = 0.87 - 0.49 * smooth(0.45, 1.39, a.abs()) - 0.42 * smooth(1.39, 2.35, a.abs())
            + 0.043 * (6. * a).sin();
        let y = edge + (1.385 - edge) * (1. - (1. - t).powi(2));
        let [w, front, back] = skull(y);
        let angle = a - 0.58 * t;
        let lift = 0.065 + 0.116 * g(a - 0.1, 0.94);
        let x = w * angle.sin();
        let z = if angle.abs() < PI / 2. {
            depth(x, y)
        } else {
            (front + back) * 0.5 + angle.cos() * (front - back) * 0.5
        };
        let root = smooth(0., 0.12, t);
        let h = lift * smooth(0., 0.32, t) * (0.86 + 0.14 * (a * 41.).sin()) * smooth(1., 0.54, t);
        let radius = 0.993 + 0.04 * root + h;
        [x * radius, y + h * t + 0.054 * t, z * radius]
    };
    add(true, stage, "hair", [112, 23], 0.69, |u, v| {
        let a = (u - 0.5) * TAU;
        let color = 0.6 + 0.38 * noise([a * 57., v * 2., 0.], 54) + 0.11 * (a * 62.).cos();
        (scalp(a, v), tint([0.23, 0.15, 0.118], color))
    })?;
    let MeshSource3d::Indexed {
        vertices,
        triangles,
    } = &mut stage.0.meshes.last_mut().unwrap().source
    else {
        unreachable!()
    };
    for k in 0..220 {
        let a = -1.55 + 3.1 * k as f64 / 220.;
        let random = noise([k as f64 * 2., 0., 0.], 39);
        let nodes: Vec<_> = (0..9)
            .map(|i| {
                let t = i as f64 / 8.;
                let [x, y, z] = scalp(a, t * (0.46 + 0.46 * random));
                let d = (0.013 + 0.034 * random) * (PI * t).sin();
                [
                    x * (1. + d),
                    y + d * t - 0.012 * (1. - t),
                    z * (1. + d),
                    0.001 + 0.008 * (1. - t),
                ]
            })
            .collect();
        let MeshSource3d::Indexed {
            vertices: mut vs,
            triangles: ts,
        } = rve_compose::surfaces::strand(&nodes, 3)?
        else {
            unreachable!()
        };
        let offset = vertices.len() as u32;
        for v in &mut vs {
            let x = random as f32;
            v.color = [0.156 + 0.16 * x, 0.1 + 0.105 * x, 0.065 + 0.09 * x, 1.]
        }
        vertices.extend(vs);
        triangles.extend(ts.into_iter().map(|t| t.map(|i| i + offset)));
    }
    Ok(())
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [out, width, opts @ ..] = args.as_slice() else {
        return Err("portrait NEW_SCENE WIDTH".into());
    };
    let expression = match opts {
        [] => None,
        [x] => Some(x.parse::<f64>()?),
        _ => return Err("portrait NEW_SCENE WIDTH [STUDIO_EXPRESSION]".into()),
    };
    if expression.is_some_and(|w| !(-1.0..=1.).contains(&w)) {
        return Err("expression outside -1..1".into());
    }
    let width = width.parse::<u32>()?;
    if !(16..=3276).contains(&width) {
        return Err("invalid width".into());
    }
    let mut stage = Stage::studio(width, width * 5 / 4);
    stage.0.samples = SpatialSamples3d::Fixed4;
    stage.0.clear_rgba = [0.042, 0.076, 0.093, 1.];
    stage.0.ambient_rgb = [0.053, 0.059, 0.085];
    stage.0.lights[0].intensity = 2.95;
    let (sy, cy) = (0.44_f64).sin_cos();
    let (sp, cp) = (-0.201_f64).sin_cos();
    stage.0.lights[0].rotation_xyzw = [cy * sp, sy * cp, -sy * sp, cy * cp];
    stage.0.lights[1].intensity = 0.46;
    stage.0.lights[2].linear_rgb = [0.54, 0.81, 1.];
    stage.0.lights[2].intensity = 1.67;
    face(expression.is_some(), &mut stage)?;
    if let Some(weight) = expression {
        use rve_compose::surfaces::{Pull, sculpt};
        // Apply the same rest-space field across the face and the independent lip patches.
        let lifts = [-1., 1.].map(|side| Pull {
            center: [0.30 * side, -0.62, 0.88],
            radii: [0.32, 0.33, 0.35],
            offset: [0.035 * side, 0.082, -0.01],
            weight,
        });
        for mesh in &mut stage.0.meshes {
            if matches!(mesh.id.as_str(), "head" | "upper-lip" | "lower-lip") {
                mesh.source = sculpt(&mesh.source, &lifts)?;
            }
        }
        hair(&mut stage)?;
    }
    let stage = stage
        .lens(22., None)
        .orbit([0., -0.165, 0.12], 9.05, 1.4, [-45., 45.], 80)?;
    let scene = Film::new(width, width * 5 / 4, 30, 81)
        .name("Portrait")
        .add(stage.layer("portrait"))
        .validated_scene()?;
    let bytes = serde_json::to_vec(&scene)?;
    std::fs::File::create_new(out)?.write_all(&bytes)?;
    Ok(())
}
