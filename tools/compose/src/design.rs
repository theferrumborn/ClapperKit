//! Native vector drawing and reusable signed-field operations.
use crate::{Color, Layer};
use rve_scene::{Content, scene3d::MeshSource3d, vector::*};
use std::sync::Arc;

#[derive(Default, Clone)]
pub struct Pen(Vec<PathCommand>);
impl Pen {
    pub fn start(mut self, to: [f64; 2]) -> Self {
        self.0.push(PathCommand::Move { to });
        self
    }
    pub fn line(mut self, to: [f64; 2]) -> Self {
        self.0.push(PathCommand::Line { to });
        self
    }
    pub fn curve(mut self, control1: [f64; 2], control2: [f64; 2], to: [f64; 2]) -> Self {
        self.0.push(PathCommand::Cubic {
            control1,
            control2,
            to,
        });
        self
    }
    pub fn close(mut self) -> Self {
        self.0.push(PathCommand::Close {});
        self
    }
    pub fn transform(mut self, f: impl Fn([f64; 2]) -> [f64; 2]) -> Self {
        for cmd in &mut self.0 {
            match cmd {
                PathCommand::Move { to } | PathCommand::Line { to } => *to = f(*to),
                PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                } => {
                    *control1 = f(*control1);
                    *control2 = f(*control2);
                    *to = f(*to)
                }
                PathCommand::Close {} => {}
            }
        }
        self
    }
    fn source(self) -> VectorSource {
        VectorSource::Inline {
            path: VectorPath {
                commands: self.0,
                fill_rule: FillRule::EvenOdd,
            },
        }
    }
    pub fn morph(
        self,
        target: Self,
        id: &str,
        color: Color,
        keys: &[(u32, f64)],
    ) -> Result<Layer, String> {
        // Keep subpaths aligned so a control point cannot interpolate into a line.
        if self.0.len() != target.0.len()
            || self
                .0
                .iter()
                .zip(&target.0)
                .any(|(a, b)| std::mem::discriminant(a) != std::mem::discriminant(b))
            || keys.is_empty()
            || keys.windows(2).any(|k| k[0].0 >= k[1].0)
            || keys.iter().any(|k| !(0.0..=1.).contains(&k.1))
        {
            return Err("morph requires matching paths and ordered unit keys".into());
        }
        let keyframes = keys
            .iter()
            .map(|&(frame, progress)| VectorMorphKeyframe {
                frame: frame.into(),
                progress,
                easing: rve_scene::Easing::Linear,
            })
            .collect();
        let shape = VectorShape {
            source: self.source(),
            fill: true,
            stroke: None,
            reveal: None,
            morph: Some(VectorMorph {
                target: target.source(),
                keyframes,
            }),
        };
        Ok(Layer::native(id, 0., 0., Content::Vector { shape }, color))
    }
    pub fn draw(self, id: &str, color: Color, fill: bool, stroke: Option<StrokeStyle>) -> Layer {
        let shape = VectorShape {
            source: self.source(),
            fill,
            stroke,
            reveal: None,
            morph: None,
        };
        Layer::native(id, 0., 0., Content::Vector { shape }, color)
    }
    pub fn ribbon(line: &[[f64; 2]], width: &[f64]) -> Result<Self, String> {
        if line.len() < 2
            || line.len() != width.len()
            || width.iter().any(|w| !w.is_finite() || *w <= 0.)
        {
            return Err("invalid ribbon widths".into());
        }
        let mut edges = vec![];
        for (i, &[x, y]) in line.iter().enumerate() {
            let [a, b] = line[i.saturating_sub(1)];
            let [c, d] = line[(i + 1).min(line.len() - 1)];
            let len = (c - a).hypot(d - b);
            if !len.is_finite() || len < 1e-10 {
                return Err("ribbon tangent undefined".into());
            }
            edges.push([-0.5, 0.5].map(|s| {
                [
                    x - s * (d - b) * width[i] / len,
                    y + s * (c - a) * width[i] / len,
                ]
            }));
        }
        let mut pen = Self::default().start(edges[0][0]);
        for p in &edges[1..] {
            pen = pen.line(p[0]);
        }
        for p in edges.iter().rev() {
            pen = pen.line(p[1]);
        }
        Ok(pen.close())
    }
}
type P = [f64; 3];
#[derive(Clone)]
pub struct Field {
    eval: Arc<dyn Fn(P) -> f64 + Send + Sync>,
    depth: u32,
    cost: u32,
}
impl Field {
    pub fn custom(f: impl Fn(P) -> f64 + Send + Sync + 'static) -> Self {
        Self {
            eval: Arc::new(f),
            depth: 1,
            cost: 1,
        }
    }
    pub fn ball(radius: f64) -> Self {
        Self::custom(move |[x, y, z]| x.hypot(y).hypot(z) - radius)
    }
    pub fn block(half: P, round: f64) -> Self {
        Self::custom(move |p| {
            let [x, y, z] = std::array::from_fn(|k| p[k].abs() - half[k] + round);
            x.max(0.).hypot(y.max(0.)).hypot(z.max(0.)) + x.max(y).max(z).min(0.) - round
        })
    }
    pub fn limb(a: P, b: P, ra: f64, rb: f64) -> Self {
        let axis = delta(b, a);
        let l = dot(axis, axis);
        Self::custom(move |p| {
            let v = delta(p, a);
            let t = (dot(v, axis) / l.max(1e-20)).clamp(0., 1.);
            let d = delta(v, axis.map(|x| x * t));
            dot(d, d).sqrt() - ra - (rb - ra) * t
        })
    }
    pub fn extrude(outline: Vec<[f64; 2]>, half_depth: f64) -> Result<Self, String> {
        if !(3..=4096).contains(&outline.len())
            || !half_depth.is_finite()
            || half_depth <= 0.
            || !outline.iter().flatten().all(|x| x.is_finite())
        {
            return Err("invalid outline".into());
        }
        let cost = outline.len() as u32;
        let mut field = Self::custom(move |[x, y, z]| {
            let mut inside = false;
            let mut d = f64::INFINITY;
            for i in 0..outline.len() {
                let [a, b] = outline[i];
                let [c, e] = outline[(i + 1) % outline.len()];
                let (u, v) = (c - a, e - b);
                if (b > y) != (e > y) && x < a + u * (y - b) / v {
                    inside = !inside
                }
                let t = (((x - a) * u + (y - b) * v) / (u * u + v * v).max(1e-24)).clamp(0., 1.);
                d = d.min((x - a - t * u).hypot(y - b - t * v));
            }
            (if inside { -d } else { d }).max(z.abs() - half_depth)
        });
        field.cost = cost;
        Ok(field)
    }
    fn join(self, b: Self, f: impl Fn(f64, f64) -> f64 + Send + Sync + 'static) -> Self {
        let depth = 1 + self.depth.max(b.depth);
        let cost = self.cost.saturating_add(b.cost);
        Self {
            depth,
            cost,
            eval: Arc::new(move |p| {
                let x = (self.eval)(p);
                let y = (b.eval)(p);
                if x.is_finite() && y.is_finite() {
                    f(x, y)
                } else {
                    f64::NAN
                }
            }),
        }
    }
    pub fn union(self, b: Self) -> Self {
        self.join(b, f64::min)
    }
    pub fn cut(self, b: Self) -> Self {
        self.join(b, |x, y| x.max(-y))
    }
    pub fn intersect(self, b: Self) -> Self {
        self.join(b, f64::max)
    }
    pub fn blend(self, b: Self, r: f64) -> Self {
        self.join(b, move |x, y| {
            if r <= 0. {
                x.min(y)
            } else {
                x.min(y) - 0.25 * (r - (x - y).abs()).max(0.).powi(2) / r
            }
        })
    }
    pub fn warp(self, f: impl Fn(P) -> P + Send + Sync + 'static) -> Self {
        Self {
            depth: self.depth + 1,
            cost: self.cost.saturating_add(1),
            eval: Arc::new(move |p| (self.eval)(f(p))),
        }
    }
    pub fn at(self, offset: P) -> Self {
        self.warp(move |p| delta(p, offset))
    }
    pub fn sample(&self, p: P) -> Result<f64, String> {
        if self.depth > 128 || self.cost > 65536 || !p.iter().all(|x| x.is_finite()) {
            return Err("field evaluation limit".into());
        }
        let v = (self.eval)(p);
        if v.is_finite() {
            Ok(v)
        } else {
            Err("nonfinite signed field".into())
        }
    }
    pub fn mesh(&self, min: P, max: P, cells: [usize; 3]) -> Result<MeshSource3d, String> {
        if (0..3).any(|k| {
            !(2..=512).contains(&cells[k]) || max[k] <= min[k] || !(max[k] - min[k]).is_finite()
        }) {
            return Err("invalid field bounds".into());
        }
        let dims = cells.map(|n| n + 1);
        let n = dims.iter().product::<usize>();
        if n > 2_000_000 || n as u64 * self.cost as u64 > 150_000_000 {
            return Err("field grid budget".into());
        }
        let stride = [1, dims[0], dims[0] * dims[1]];
        let step: P = std::array::from_fn(|k| (max[k] - min[k]) / cells[k] as f64);
        let point = |q: [usize; 3]| std::array::from_fn(|k| min[k] + step[k] * q[k] as f64);
        let coord = |i: usize| std::array::from_fn(|k| (i / stride[k]) % dims[k]);
        let mut grid = vec![[0.; 4]; n];
        for (i, s) in grid.iter_mut().enumerate() {
            let q = coord(i);
            let value = self.sample(point(q))?;
            if value <= 0. && (0..3).any(|k| q[k] == 0 || q[k] == cells[k]) {
                return Err("surface touches bounds, expand field box".into());
            }
            // Nudge exact ties to avoid coincident lattice-corner intersections.
            s[3] = if value == 0. { -1e-8 * step[0] } else { -value };
        }
        for i in 0..n {
            let q = coord(i);
            for k in 0..3 {
                let a = if q[k] == 0 { i } else { i - stride[k] };
                let b = if q[k] == cells[k] { i } else { i + stride[k] };
                grid[i][k] = (grid[a][3] - grid[b][3]) / (step[k] * ((b - a) / stride[k]) as f64);
            }
        }
        let mesh = crate::fluid::extract(dims, point, &grid, 0.)?;
        if let MeshSource3d::Indexed { triangles, .. } = &mesh
            && triangles.len() > 65536
        {
            return Err("reduce field resolution".into());
        }
        Ok(mesh)
    }
}
pub(crate) fn delta(a: P, b: P) -> P {
    std::array::from_fn(|k| a[k] - b[k])
}
pub(crate) fn dot(a: P, b: P) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

// An ordered graph keeps references acyclic and editable as data.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Node {
    Ball {
        radius: f64,
    },
    Box {
        half: P,
        round: f64,
    },
    Limb {
        a: P,
        b: P,
        radii: [f64; 2],
    },
    Translate {
        input: usize,
        offset: P,
    },
    Scale {
        input: usize,
        factors: P,
    },
    RotateY {
        input: usize,
        degrees: f64,
    },
    Union {
        left: usize,
        right: usize,
        smooth: f64,
    },
    Subtract {
        left: usize,
        right: usize,
    },
    Intersect {
        left: usize,
        right: usize,
    },
}
pub fn graph(nodes: &[Node]) -> Result<Field, String> {
    if nodes.is_empty() || nodes.len() > 1024 {
        return Err("expected 1..1024 nodes".into());
    }
    let mut fields: Vec<Field> = vec![];
    for node in nodes {
        let get = |index: usize| {
            fields
                .get(index)
                .cloned()
                .ok_or_else(|| format!("missing or forward input {index} at node {}", fields.len()))
        };
        let positive = |x: f64| x.is_finite() && x > 0.;
        let field = match *node {
            Node::Ball { radius } if positive(radius) => Field::ball(radius),
            Node::Box { half, round }
                if round >= 0. && half.iter().all(|&x| positive(x) && x >= round) =>
            {
                Field::block(half, round)
            }
            Node::Limb {
                a,
                b,
                radii: [r, s],
            } if positive(r) && positive(s) && a.into_iter().chain(b).all(f64::is_finite) => {
                Field::limb(a, b, r, s)
            }
            Node::Translate { input, offset } if offset.into_iter().all(f64::is_finite) => {
                get(input)?.at(offset)
            }
            Node::Scale { input, factors } if factors.iter().all(|x| positive(x.abs())) => {
                let scale = factors
                    .map(f64::abs)
                    .into_iter()
                    .fold(f64::INFINITY, f64::min);
                let f = get(input)?;
                Field {
                    depth: f.depth + 1,
                    cost: f.cost + 1,
                    eval: Arc::new(move |p| {
                        (f.eval)(std::array::from_fn(|i| p[i] / factors[i])) * scale
                    }),
                }
            }
            Node::RotateY { input, degrees } if degrees.is_finite() => {
                let (s, c) = degrees.to_radians().sin_cos();
                get(input)?.warp(move |[x, y, z]| [c * x - s * z, y, c * z + s * x])
            }
            Node::Union {
                left,
                right,
                smooth,
            } if smooth.is_finite() && smooth >= 0. => get(left)?.blend(get(right)?, smooth),
            Node::Subtract { left, right } => get(left)?.cut(get(right)?),
            Node::Intersect { left, right } => get(left)?.intersect(get(right)?),
            _ => return Err(format!("invalid parameters at node {}", fields.len())),
        };
        if field.cost > 65536 || field.depth > 128 {
            return Err("graph evaluation limit".into());
        }
        fields.push(field)
    }
    fields.pop().ok_or("empty graph".into())
}
impl Field {
    pub fn section(
        &self,
        min: [f64; 2],
        max: [f64; 2],
        z: f64,
        cells: [usize; 2],
    ) -> Result<Pen, String> {
        if (0..2).any(|k| !(2..=1024).contains(&cells[k]) || max[k] <= min[k])
            || self.cost as u64 * (cells[0] + 1) as u64 * (cells[1] + 1) as u64 > 150_000_000
        {
            return Err("invalid cross section budget".into());
        }
        let [nx, ny] = cells;
        let point = |i: usize| {
            [
                min[0] + (max[0] - min[0]) * (i % (nx + 1)) as f64 / nx as f64,
                min[1] + (max[1] - min[1]) * (i / (nx + 1)) as f64 / ny as f64,
            ]
        };
        let mut values = vec![];
        for i in 0..(nx + 1) * (ny + 1) {
            let [x, y] = point(i);
            let d = self.sample([x, y, z])?;
            if d <= 0.
                && (i % (nx + 1) == 0
                    || i % (nx + 1) == nx
                    || i / (nx + 1) == 0
                    || i / (nx + 1) == ny)
            {
                return Err("section touches boundary".into());
            }
            values.push(if d == 0. { 1e-9 } else { d });
        }
        // Join by lattice edge identity, so holes and disconnected islands survive.
        let mut links = std::collections::BTreeMap::new();
        for y in 0..ny {
            for x in 0..nx {
                let a = y * (nx + 1) + x;
                let b = a + nx + 1;
                for t in [[a, a + 1, b + 1], [a, b + 1, b]] {
                    let mut enter = None;
                    let mut exit = None;
                    for k in 0..3 {
                        let (i, j) = (t[k], t[(k + 1) % 3]);
                        if values[i] < 0. && values[j] > 0. {
                            exit = Some((i, j))
                        }
                        if values[i] > 0. && values[j] < 0. {
                            enter = Some((j, i))
                        }
                    }
                    if let (Some(e), Some(f)) = (enter, exit) {
                        links.insert(e, f);
                    }
                    if links.len() > 32768 {
                        return Err("section path too complex".into());
                    }
                }
            }
        }
        if links.is_empty() {
            return Err("empty section".into());
        }
        let mut pen = Pen::default();
        while let Some(&first) = links.keys().next() {
            let mut edge = first;
            loop {
                let (i, j) = edge;
                let a = point(i);
                let b = point(j);
                let t = values[i] / (values[i] - values[j]);
                let p = std::array::from_fn(|k| a[k] + t * (b[k] - a[k]));
                pen = if edge == first {
                    pen.start(p)
                } else {
                    pen.line(p)
                };
                edge = links.remove(&edge).ok_or("open contour")?;
                if edge == first {
                    break;
                }
            }
            pen = pen.close();
        }
        Ok(pen)
    }
}

// The convex hull of a cubic's controls contains every point on the curve.
// Reserve an extra pixel around general paths for antialiasing.
#[derive(Clone, Copy)]
struct Footprint {
    low: [f64; 2],
    high: [f64; 2],
}

impl Footprint {
    fn disjoint(self, other: Self) -> bool {
        (0..2).any(|axis| self.high[axis] <= other.low[axis] || other.high[axis] <= self.low[axis])
    }
    fn from_path(path: &VectorPath) -> Self {
        let mut bounds = Self {
            low: [f64::INFINITY; 2],
            high: [f64::NEG_INFINITY; 2],
        };
        let mut include = |point: [f64; 2]| {
            for (i, value) in point.into_iter().enumerate() {
                bounds.low[i] = bounds.low[i].min(value);
                bounds.high[i] = bounds.high[i].max(value);
            }
        };
        for command in &path.commands {
            match *command {
                PathCommand::Move { to } | PathCommand::Line { to } => include(to),
                PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                } => {
                    include(control1);
                    include(control2);
                    include(to);
                }
                PathCommand::Close {} => {}
            }
        }
        // Pixel-aligned perimeter rectangles cover half-open pixel ranges.
        let aligned = matches!(path.commands.as_slice(),[
            PathCommand::Move{to:a},PathCommand::Line{to:b},PathCommand::Line{to:c},
            PathCommand::Line{to:d},PathCommand::Close{}
        ] if a[1]==b[1] && b[0]==c[0] && c[1]==d[1] && d[0]==a[0] &&
            a[0]<c[0] && a[1]<c[1] && a.iter().chain(c).all(|v|v.fract()==0. && v.abs()<=65536.));
        if !aligned {
            bounds.low = bounds.low.map(|v| v.floor() - 1.);
            bounds.high = bounds.high.map(|v| v.ceil() + 1.);
        }
        bounds
    }
}

fn static_fill(layer: &Layer) -> Option<&VectorPath> {
    if layer.attachment.is_some()
        || layer.highlight.is_some()
        || layer.mask.is_some()
        || layer.gradient.is_some()
        || layer.anchor.is_some()
        || layer.depth.is_some()
        || !layer.depth_keys.is_empty()
        || !layer.effects.is_empty()
        || !layer.animations.is_empty()
        || layer.opacity != 1.
        || layer.color.0[3] != 1.
        || layer.x != 0.
        || layer.y != 0.
        || layer.rotation_degrees != 0.
        || layer.scale_x != 1.
        || layer.scale_y != 1.
    {
        return None;
    }
    let crate::Content::Native(content) = &layer.content else {
        return None;
    };
    let Content::Vector { shape } = content.as_ref() else {
        return None;
    };
    let VectorSource::Inline { path } = &shape.source else {
        return None;
    };
    (shape.fill
        && shape.stroke.is_none()
        && shape.reveal.is_none()
        && shape.morph.is_none()
        && matches!(path.commands.last(), Some(PathCommand::Close {})))
    .then_some(path)
}

impl crate::Film {
    /// Opt in after layout. Preserve paint order across every intersecting or unknown footprint.
    pub fn batch_static(mut self) -> Result<Self, String> {
        if self.camera.is_some() || self.rig.is_some() {
            return Err("batch static scenery before adding a rig or camera".into());
        }
        let limits = rve_scene::ResourceLimits::default();
        if self.layers.len() > limits.max_expanded_layers {
            return Err("too many input layers for static batching".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for layer in &self.layers {
            if layer.id.trim().is_empty() || !ids.insert(&layer.id) {
                return Err(format!("invalid or duplicate input layer {}", layer.id));
            }
        }
        let mut output: Vec<Layer> = Vec::new();
        let mut batches: Vec<(usize, Vec<Footprint>)> = Vec::new();
        for layer in self.layers {
            let Some(path) = static_fill(&layer) else {
                batches.clear();
                output.push(layer);
                continue;
            };
            path.validate(&limits.vector)
                .map_err(|e| format!("{}: {e:?}", layer.id))?;
            let area = Footprint::from_path(path);
            let mut merged = false;
            for (index, areas) in batches.iter_mut().rev() {
                // Crossing even a different colour would change occlusion.
                if areas.iter().any(|previous| !area.disjoint(*previous)) {
                    break;
                }
                let candidate = &mut output[*index];
                if candidate.color.0 != layer.color.0
                    || candidate.start_frame != layer.start_frame
                    || candidate.end_frame != layer.end_frame
                {
                    continue;
                }
                if let crate::Content::Native(content) = &mut candidate.content
                    && let Content::Vector { shape } = Arc::make_mut(content)
                    && let VectorSource::Inline { path: base } = &mut shape.source
                    && base.fill_rule == path.fill_rule
                    && base.commands.len() + path.commands.len() <= limits.vector.max_commands
                {
                    base.commands.extend_from_slice(&path.commands);
                    areas.push(area);
                    merged = true;
                    break;
                }
            }
            if !merged {
                batches.push((output.len(), vec![area]));
                output.push(layer);
            }
        }
        self.layers = output;
        Ok(self)
    }
}
