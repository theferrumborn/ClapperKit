//! Data-only local FK, named acting states and complete checked part placement.

use crate::{
    Content, Easing, EvaluatedProjection, Layer, ResourceLimits, Scene, Transform, ValidationError,
    VisualView, valid_id,
};
use rve_core::Affine2D;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct Rig {
    #[serde(default)]
    /// Bone hierarchy and rest transforms.
    pub bones: Vec<Bone>,
    #[serde(default)]
    /// Named bone transform states.
    pub poses: Vec<NamedPose>,
    #[serde(default)]
    /// Named per-layer transform states.
    pub expressions: Vec<NamedExpression>,
    #[serde(default)]
    /// Timed pose and expression keys.
    pub playback: RigPlayback,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bone {
    /// Bone identifier within the rig.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional parent bone ID.
    pub parent: Option<String>,
    #[serde(default)]
    /// Rest transform relative to the parent bone.
    pub rest: BoneTransform,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BoneTransform {
    /// Horizontal translation relative to the parent in local pixels.
    pub x: f64,
    /// Vertical translation relative to the parent in local pixels.
    pub y: f64,
    /// Clockwise screen rotation relative to the parent in degrees.
    pub rotation_degrees: f64,
    /// Horizontal scale relative to the parent.
    pub scale_x: f64,
    /// Vertical scale relative to the parent.
    pub scale_y: f64,
}

impl Default for BoneTransform {
    fn default() -> Self {
        Self {
            x: 0.,
            y: 0.,
            rotation_degrees: 0.,
            scale_x: 1.,
            scale_y: 1.,
        }
    }
}

impl BoneTransform {
    fn matrix(self) -> Affine2D {
        Affine2D::from_trs(
            self.x,
            self.y,
            self.rotation_degrees,
            self.scale_x,
            self.scale_y,
        )
    }
    fn singular(self) -> bool {
        self.scale_x == 0. || self.scale_y == 0.
    }
    fn mix(self, other: Self, t: f64) -> Result<Self, &'static str> {
        if !t.is_finite() {
            return Err("nonfinite named-state interpolation");
        }
        let (scale_x, underflow_x) = mix_scalar(self.scale_x, other.scale_x, t);
        let (scale_y, underflow_y) = mix_scalar(self.scale_y, other.scale_y, t);
        if underflow_x || underflow_y {
            return Err("nonzero scale interpolation underflowed to zero");
        }
        Ok(Self {
            x: mix_scalar(self.x, other.x, t).0,
            y: mix_scalar(self.y, other.y, t).0,
            rotation_degrees: mix_scalar(self.rotation_degrees, other.rotation_degrees, t).0,
            scale_x,
            scale_y,
        })
    }
}

fn mix_scalar(a: f64, b: f64, t: f64) -> (f64, bool) {
    if a == b || t == 0. {
        return (a, false);
    }
    if t == 1. {
        return (b, false);
    }
    let scale = a.abs().max(b.abs());
    // Normalize before weighting: min_subnormal*.5 twice must not manufacture an intentional zero.
    let unit = (a / scale) * (1. - t) + (b / scale) * t;
    let result = unit * scale;
    (result, result == 0. && unit != 0.)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NamedPose {
    /// Pose identifier.
    pub id: String,
    #[serde(default)]
    /// Bone transform deltas applied by the pose.
    pub bones: Vec<PoseBone>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PoseBone {
    /// ID of the affected bone.
    pub bone: String,
    /// Transform delta applied to the bone.
    pub delta: BoneTransform,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NamedExpression {
    /// Expression identifier.
    pub id: String,
    #[serde(default)]
    /// Layer transform deltas applied by the expression.
    pub parts: Vec<ExpressionPart>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpressionPart {
    /// ID of the affected layer.
    pub layer: String,
    /// Local transform and opacity delta for the layer.
    pub delta: Transform,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct RigPlayback {
    #[serde(default)]
    /// Timed keys selecting named poses.
    pub poses: Vec<NamedKeyframe>,
    #[serde(default)]
    /// Timed keys selecting named expressions.
    pub expressions: Vec<NamedKeyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NamedKeyframe {
    /// Frame of the key on the local owner clock.
    pub frame: u64,
    /// ID of the selected named state.
    pub value: String,
    #[serde(default)]
    /// Interpolation from this key to the next.
    pub easing: Easing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RigAttachment {
    /// ID of the bone carrying the layer.
    pub bone: String,
    #[serde(default)]
    /// Coordinates used for the layer mask.
    pub mask_space: RigMaskSpace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum RigMaskSpace {
    #[default]
    Owner,
    Bone,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EvaluatedAffine {
    pub matrix: Affine2D,
    pub opacity: f64,
    pub intentional_singular: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EvaluatedRigLayer {
    pub source: EvaluatedAffine,
    pub mask: Option<EvaluatedAffine>,
}

fn fail(path: impl Into<String>, message: impl Into<String>) -> ValidationError {
    ValidationError {
        path: path.into(),
        message: message.into(),
    }
}
fn geometry(
    path: &str,
    frame: impl std::fmt::Display,
    detail: impl std::fmt::Display,
) -> ValidationError {
    fail(path, format!("rig geometry at frame {frame}: {detail}"))
}

fn topology(rig: &Rig, maximum: usize) -> Result<Vec<usize>, String> {
    let ids: BTreeMap<_, _> = rig
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id.as_str(), i))
        .collect();
    if ids.len() != rig.bones.len() {
        return Err("duplicate bone ID".into());
    }
    fn visit(
        i: usize,
        depth: usize,
        rig: &Rig,
        ids: &BTreeMap<&str, usize>,
        states: &mut [u8],
        order: &mut Vec<usize>,
        maximum: usize,
    ) -> Result<(), String> {
        if depth > maximum {
            return Err("bone parent depth exceeds resource budget".into());
        }
        if states[i] == 1 {
            return Err("cyclic bone parent reference".into());
        }
        if states[i] == 2 {
            return Ok(());
        }
        states[i] = 1;
        if let Some(parent) = &rig.bones[i].parent {
            let parent = *ids.get(parent.as_str()).ok_or("unknown parent bone")?;
            visit(parent, depth + 1, rig, ids, states, order, maximum)?;
        }
        states[i] = 2;
        order.push(i);
        Ok(())
    }
    let mut states = vec![0; rig.bones.len()];
    let mut order = Vec::with_capacity(rig.bones.len());
    for i in 0..rig.bones.len() {
        visit(i, 1, rig, &ids, &mut states, &mut order, maximum)?;
    }
    // A previously visited parent still contributes its complete ancestry depth.
    let mut depths = vec![1usize; rig.bones.len()];
    for &i in &order {
        if let Some(parent) = &rig.bones[i].parent {
            depths[i] = depths[ids[parent.as_str()]] + 1;
        }
        if depths[i] > maximum {
            return Err("bone parent depth exceeds resource budget".into());
        }
    }
    Ok(order)
}

fn channels(transform: BoneTransform) -> [f64; 5] {
    [
        transform.x,
        transform.y,
        transform.rotation_degrees,
        transform.scale_x,
        transform.scale_y,
    ]
}
// Keep the pivot in the local matrix before composing bone and camera transforms.
fn transform_matrix(transform: Transform) -> Affine2D {
    let mut matrix = bone_channels(transform).matrix();
    if let Some([x, y]) = transform.anchor {
        matrix.x += x - matrix.a * x - matrix.c * y;
        matrix.y += y - matrix.b * x - matrix.d * y;
    }
    matrix
}

fn bone_channels(transform: Transform) -> BoneTransform {
    BoneTransform {
        x: transform.x,
        y: transform.y,
        rotation_degrees: transform.rotation_degrees,
        scale_x: transform.scale_x,
        scale_y: transform.scale_y,
    }
}

fn playback_errors(
    playback: &RigPlayback,
    rig: &Rig,
    duration: u64,
    path: &str,
) -> Vec<ValidationError> {
    let mut errors = Vec::new();
    let poses: BTreeSet<_> = rig.poses.iter().map(|pose| pose.id.as_str()).collect();
    let expressions: BTreeSet<_> = rig
        .expressions
        .iter()
        .map(|expression| expression.id.as_str())
        .collect();
    for (name, keys, ids) in [
        ("poses", &playback.poses, &poses),
        ("expressions", &playback.expressions, &expressions),
    ] {
        let mut previous = None;
        for (i, key) in keys.iter().enumerate() {
            let key_path = format!("{path}.{name}[{i}]");
            if !ids.contains(key.value.as_str()) {
                errors.push(fail(&key_path, "unknown named rig state"));
            }
            if key.frame > duration || previous.is_some_and(|frame| key.frame <= frame) {
                errors.push(fail(
                    &key_path,
                    "named keys must strictly increase within owning duration",
                ));
            }
            if let Err(error) = key.easing.validate() {
                errors.push(fail(&key_path, error));
            }
            previous = Some(key.frame);
        }
    }
    errors
}

impl Scene {
    pub(crate) fn rig_keyframe_count(&self) -> usize {
        let visual = std::iter::once(self.visual())
            .chain(self.compositions.iter().map(|d| d.visual(self.seed)));
        visual.fold(0usize, |count, view| {
            let keys = view.rig.map_or(0, |rig| {
                rig.playback
                    .poses
                    .len()
                    .saturating_add(rig.playback.expressions.len())
            });
            view.layers
                .iter()
                .fold(count.saturating_add(keys), |count, layer| {
                    count.saturating_add(
                        layer
                            .rig_playback
                            .as_ref()
                            .map_or(0, |p| p.poses.len().saturating_add(p.expressions.len())),
                    )
                })
        })
    }

    pub(crate) fn rig_validation_errors(&self, limits: &ResourceLimits) -> Vec<ValidationError> {
        let visuals: Vec<_> = std::iter::once(("rig".to_owned(), self.visual()))
            .chain(
                self.compositions
                    .iter()
                    .enumerate()
                    .map(|(i, d)| (format!("compositions[{i}].rig"), d.visual(self.seed))),
            )
            .collect();
        let mut total_bones = 0usize;
        let mut total_poses = 0usize;
        let mut total_expressions = 0usize;
        let mut errors = Vec::new();
        // Check collection lengths before constructing ID maps or iterating per-override diagnostics.
        for (path, view) in &visuals {
            if let Some(rig) = view.rig {
                if rig.bones.len() > limits.max_rig_bones.min(256)
                    || rig.poses.len() > limits.max_rig_poses.min(128)
                    || rig.expressions.len() > limits.max_rig_expressions.min(128)
                {
                    return vec![fail(path, "rig collection exceeds resource budget")];
                }
                total_bones = total_bones.saturating_add(rig.bones.len());
                total_poses = rig
                    .poses
                    .iter()
                    .fold(total_poses, |n, p| n.saturating_add(p.bones.len()));
                total_expressions = rig
                    .expressions
                    .iter()
                    .fold(total_expressions, |n, p| n.saturating_add(p.parts.len()));
            }
        }
        if total_bones > limits.max_total_rig_bones.min(4096)
            || total_poses > limits.max_rig_pose_overrides.min(65536)
            || total_expressions > limits.max_rig_expression_overrides.min(65536)
        {
            errors.push(fail(
                "rig",
                "aggregate rig bones/overrides exceed resource budget",
            ));
        }
        if self.rig_keyframe_count() > limits.max_keyframes {
            errors.push(fail(
                "rig.playback",
                "aggregate rig keyframes exceed resource budget",
            ));
        }
        if !errors.is_empty() {
            return errors;
        }
        let definitions: BTreeMap<_, _> = self
            .compositions
            .iter()
            .map(|d| (d.id.as_str(), d))
            .collect();
        let coordinate = |value: f64| value.is_finite() && value.abs() <= limits.max_abs_coordinate;
        for (path, view) in visuals {
            let layers: BTreeSet<_> = view.layers.iter().map(|layer| layer.id.as_str()).collect();
            if let Some(rig) = view.rig {
                if self.schema_version < 8 {
                    errors.push(fail(&path, "rig requires schema v8"));
                }
                let bone_ids: BTreeSet<_> = rig.bones.iter().map(|bone| bone.id.as_str()).collect();
                for (i, bone) in rig.bones.iter().enumerate() {
                    if !valid_id(&bone.id) || !channels(bone.rest).into_iter().all(coordinate) {
                        errors.push(fail(
                            format!("{path}.bones[{i}]"),
                            "invalid bone ID or bounded finite rest transform",
                        ));
                    }
                }
                if let Err(error) = topology(rig, limits.max_rig_depth.min(64)) {
                    errors.push(fail(&path, error));
                }
                let mut pose_ids = BTreeSet::new();
                for (i, pose) in rig.poses.iter().enumerate() {
                    let p = format!("{path}.poses[{i}]");
                    if !valid_id(&pose.id) || !pose_ids.insert(&pose.id) {
                        errors.push(fail(&p, "invalid or duplicate pose ID"));
                    }
                    if pose.bones.len() > rig.bones.len() {
                        errors.push(fail(&p, "pose overrides exceed owner bone count"));
                        continue;
                    }
                    let mut overridden = BTreeSet::new();
                    for item in &pose.bones {
                        if !bone_ids.contains(item.bone.as_str())
                            || !overridden.insert(&item.bone)
                            || !channels(item.delta).into_iter().all(coordinate)
                        {
                            errors.push(fail(
                                &p,
                                "unknown/repeated pose bone or invalid bounded transform",
                            ));
                        }
                    }
                }
                let mut expression_ids = BTreeSet::new();
                for (i, expression) in rig.expressions.iter().enumerate() {
                    let p = format!("{path}.expressions[{i}]");
                    if !valid_id(&expression.id) || !expression_ids.insert(&expression.id) {
                        errors.push(fail(&p, "invalid or duplicate expression ID"));
                    }
                    if expression.parts.len() > view.layers.len() {
                        errors.push(fail(&p, "expression overrides exceed owner layer count"));
                        continue;
                    }
                    let mut overridden = BTreeSet::new();
                    for item in &expression.parts {
                        if !layers.contains(item.layer.as_str())
                            || !overridden.insert(&item.layer)
                            || !channels(bone_channels(item.delta))
                                .into_iter()
                                .all(coordinate)
                            || item.delta.anchor.is_some_and(|anchor| {
                                self.schema_version < 34 || !anchor.into_iter().all(coordinate)
                            })
                            || !item.delta.opacity.is_finite()
                            || !(0.0..=1.0).contains(&item.delta.opacity)
                        {
                            errors.push(fail(&p,"unknown/repeated expression part or invalid bounded transform/opacity"));
                        }
                    }
                }
                errors.extend(playback_errors(
                    &rig.playback,
                    rig,
                    view.duration_frames,
                    &format!("{path}.playback"),
                ));
            }
            for (i, layer) in view.layers.iter().enumerate() {
                let p = format!("{path}.layers[{i}]");
                if self.schema_version < 8
                    && (layer.rig_attachment.is_some() || layer.rig_playback.is_some())
                {
                    errors.push(fail(&p, "rig attachment/playback requires schema v8"));
                }
                if let Some(attachment) = &layer.rig_attachment
                    && !view
                        .rig
                        .is_some_and(|rig| rig.bones.iter().any(|bone| bone.id == attachment.bone))
                {
                    errors.push(fail(&p, "rig attachment requires a known owner bone"));
                }
                if let Some(playback) = &layer.rig_playback {
                    let child = match &layer.content {
                        Content::Composition { composition } => {
                            definitions.get(composition.as_str()).copied()
                        }
                        _ => None,
                    };
                    match child.and_then(|child| child.rig.as_ref().map(|rig| (child, rig))) {
                        Some((child, rig)) => errors.extend(playback_errors(
                            playback,
                            rig,
                            child.duration_frames,
                            &format!("{p}.rig_playback"),
                        )),
                        None => errors.push(fail(
                            &p,
                            "rig_playback requires a composition whose definition owns a rig",
                        )),
                    }
                }
            }
        }
        errors
    }
}

fn bracket<T: crate::sample::SceneTime>(
    keys: &[NamedKeyframe],
    frame: T,
) -> Option<(&str, &str, f64)> {
    let first = keys.first()?;
    if frame <= T::integer(first.frame) {
        return Some((&first.value, &first.value, 0.));
    }
    let next = keys.partition_point(|key| T::integer(key.frame) <= frame);
    if next == keys.len() {
        let last = &keys[next - 1];
        return Some((&last.value, &last.value, 0.));
    }
    let (a, b) = (&keys[next - 1], &keys[next]);
    // Absolute indices can exceed 2^53; only the checked segment offsets become floats.
    Some((
        &a.value,
        &b.value,
        if a.easing == Easing::Step {
            0.0
        } else {
            a.easing.evaluate(frame.ratio(a.frame, b.frame))
        },
    ))
}

pub(crate) struct EvaluatedRig<'a> {
    bones: BTreeMap<&'a str, (Affine2D, bool)>,
    expressions: BTreeMap<&'a str, Transform>,
}

impl Rig {
    pub(crate) fn evaluate<'a, T: crate::sample::SceneTime>(
        &'a self,
        playback: Option<&RigPlayback>,
        frame: T,
        path: &str,
    ) -> Result<EvaluatedRig<'a>, ValidationError> {
        let playback = playback.unwrap_or(&self.playback);
        let mut a = BTreeMap::new();
        let mut b = BTreeMap::new();
        let mut t = 0.;
        if let Some((first, last, eased)) = bracket(&playback.poses, frame) {
            t = eased;
            for (id, target) in [(first, &mut a), (last, &mut b)] {
                let pose = self
                    .poses
                    .iter()
                    .find(|pose| pose.id == id)
                    .ok_or_else(|| geometry(path, frame, "unknown named pose"))?;
                target.extend(
                    pose.bones
                        .iter()
                        .map(|item| (item.bone.as_str(), item.delta)),
                );
            }
        }
        let mut bones = BTreeMap::new();
        for i in topology(self, 64).map_err(|error| geometry(path, frame, error))? {
            let bone = &self.bones[i];
            let delta = a
                .get(bone.id.as_str())
                .copied()
                .unwrap_or_default()
                .mix(b.get(bone.id.as_str()).copied().unwrap_or_default(), t)
                .map_err(|error| geometry(path, frame, error))?;
            let (parent, parent_zero) = bone
                .parent
                .as_ref()
                .map_or((Affine2D::identity(), false), |id| bones[id.as_str()]);
            let zero = parent_zero || bone.rest.singular() || delta.singular();
            let matrix = parent.compose(bone.rest.matrix()).compose(delta.matrix());
            // Intermediate joints are not raster sources: descendants/camera may compensate their scale.
            // Check actual f64 coefficients here; enforce the shared f32/inverse domain only at final parts.
            if [matrix.a, matrix.b, matrix.c, matrix.d, matrix.x, matrix.y]
                .iter()
                .any(|value| !value.is_finite())
            {
                return Err(geometry(
                    &format!("{path}.bones[{}]", bone.id),
                    frame,
                    "nonfinite FK coefficients",
                ));
            }
            bones.insert(bone.id.as_str(), (matrix, zero));
        }
        let mut a = BTreeMap::new();
        let mut b = BTreeMap::new();
        let mut t = 0.;
        if let Some((first, last, eased)) = bracket(&playback.expressions, frame) {
            t = eased;
            for (id, target) in [(first, &mut a), (last, &mut b)] {
                let expression = self
                    .expressions
                    .iter()
                    .find(|expression| expression.id == id)
                    .ok_or_else(|| geometry(path, frame, "unknown named expression"))?;
                target.extend(
                    expression
                        .parts
                        .iter()
                        .map(|item| (item.layer.as_str(), item.delta)),
                );
            }
        }
        let mut expressions = BTreeMap::new();
        for id in a.keys().chain(b.keys()).copied().collect::<BTreeSet<_>>() {
            let first = a.get(id).copied().unwrap_or_default();
            let last = b.get(id).copied().unwrap_or_default();
            let channels = bone_channels(first)
                .mix(bone_channels(last), t)
                .map_err(|error| geometry(path, frame, error))?;
            let opacity = mix_scalar(first.opacity, last.opacity, t).0.clamp(0., 1.);
            if !opacity.is_finite() {
                return Err(geometry(path, frame, "nonfinite expression opacity"));
            }
            // Interpolate authored local pivots with missing pivots at the legacy origin.
            let anchor = match (first.anchor, last.anchor) {
                (None, None) => None,
                (first, last) => {
                    let first = first.unwrap_or([0., 0.]);
                    let last = last.unwrap_or([0., 0.]);
                    Some([
                        mix_scalar(first[0], last[0], t).0,
                        mix_scalar(first[1], last[1], t).0,
                    ])
                }
            };
            expressions.insert(
                id,
                Transform {
                    x: channels.x,
                    y: channels.y,
                    rotation_degrees: channels.rotation_degrees,
                    scale_x: channels.scale_x,
                    scale_y: channels.scale_y,
                    opacity,
                    anchor,
                },
            );
        }
        Ok(EvaluatedRig { bones, expressions })
    }
}

#[derive(Default)]
pub(crate) struct RigEvaluationContext {
    pub work: u128,
    paths: BTreeMap<usize, Arc<rve_animation::CompiledPath>>,
    path_bytes: usize,
}

impl RigEvaluationContext {
    fn path<T: crate::sample::SceneTime>(
        &mut self,
        motion: &crate::MotionPathAnimation,
        path: &str,
        frame: T,
    ) -> Result<Arc<rve_animation::CompiledPath>, ValidationError> {
        // Immutable declared object identity is local to this tree evaluation, never a pixel-cache key.
        let id = &motion.path as *const rve_animation::MotionPath as usize;
        if let Some(compiled) = self.paths.get(&id) {
            return Ok(Arc::clone(compiled));
        }
        let limits = crate::ProceduralLimits::default();
        let bytes = motion
            .estimated_cache_bytes(0, &limits.path)
            .ok_or_else(|| geometry(path, frame, "rig motion-path preparation byte overflow"))?;
        let total = self
            .path_bytes
            .checked_add(bytes)
            .ok_or_else(|| geometry(path, frame, "rig motion-path preparation byte overflow"))?;
        if self.paths.len() >= limits.max_motion_paths || total > limits.max_compiled_path_bytes {
            return Err(geometry(
                path,
                frame,
                "rig motion-path preparation exceeds resource budget",
            ));
        }
        let compiled = Arc::new(
            motion
                .path
                .compile(&limits.path)
                .map_err(|error| geometry(path, frame, error))?,
        );
        self.paths.insert(id, Arc::clone(&compiled));
        self.path_bytes = total;
        Ok(compiled)
    }
}

fn layer_transform<T: crate::sample::SceneTime>(
    layer: &Layer,
    frame: T,
    path: &str,
    context: &mut RigEvaluationContext,
) -> Result<Transform, ValidationError> {
    let mut transform = frame.layer_transform(layer);
    if let Some(motion) = &layer.motion_path {
        let compiled = context.path(motion, path, frame)?;
        let local = frame
            .local(layer)
            .ok_or_else(|| geometry(path, frame, "inactive part clock"))?;
        let reversed = layer
            .timeline
            .as_ref()
            .map(|timeline| frame.mapping(timeline))
            .transpose()
            .map_err(|error| geometry(path, frame, error))?
            .flatten()
            .is_some_and(|sample| sample.1);
        let sample = local
            .path_sample(&compiled, local.progress(motion), reversed)
            .map_err(|error| geometry(path, frame, error))?;
        transform.x += sample.position[0];
        transform.y += sample.position[1];
        if motion.orient_to_path {
            transform.rotation_degrees += sample.angle_degrees;
        }
    }
    Ok(transform)
}

fn projected<T: crate::sample::SceneTime>(
    mut matrix: Affine2D,
    projection: Option<EvaluatedProjection>,
    zero: bool,
    opacity: f64,
    path: &str,
    frame: T,
) -> Result<EvaluatedAffine, ValidationError> {
    if let Some(projection) = projection {
        let (sin, cos) = (-projection.roll_degrees).to_radians().sin_cos();
        let x = matrix.x - projection.camera_xy[0];
        let y = matrix.y - projection.camera_xy[1];
        let linear = Affine2D::from_trs(
            0.,
            0.,
            -projection.roll_degrees,
            projection.scale,
            projection.scale,
        );
        matrix = linear.compose(matrix);
        // Do not subtract two independently scaled large origins.
        matrix.x = projection.center[0] + projection.scale * (cos * x - sin * y);
        matrix.y = projection.center[1] + projection.scale * (sin * x + cos * y);
    }
    if !opacity.is_finite() {
        return Err(geometry(path, frame, "nonfinite part opacity"));
    }
    let matrix = matrix
        .checked(zero)
        .map_err(|error| geometry(path, frame, error))?;
    Ok(EvaluatedAffine {
        matrix,
        opacity,
        intentional_singular: zero,
    })
}

impl EvaluatedRig<'_> {
    pub(crate) fn layer<T: crate::sample::SceneTime>(
        &self,
        layer: &Layer,
        frame: T,
        projection: Option<EvaluatedProjection>,
        path: &str,
        context: &mut RigEvaluationContext,
    ) -> Result<EvaluatedRigLayer, ValidationError> {
        let (bone, bone_zero) = layer.rig_attachment.as_ref().map_or(
            Ok((Affine2D::identity(), false)),
            |attachment| {
                self.bones
                    .get(attachment.bone.as_str())
                    .copied()
                    .ok_or_else(|| geometry(path, frame, "unknown attachment bone"))
            },
        )?;
        let base = layer_transform(layer, frame, path, context)?;
        let expression = self
            .expressions
            .get(layer.id.as_str())
            .copied()
            .unwrap_or_default();
        let zero =
            bone_zero || bone_channels(base).singular() || bone_channels(expression).singular();
        let source = projected(
            bone.compose(transform_matrix(base))
                .compose(transform_matrix(expression)),
            projection,
            zero,
            base.opacity * expression.opacity,
            path,
            frame,
        )?;
        let mask = if zero {
            None
        } else {
            layer
                .mask
                .as_ref()
                .map(|mask| {
                    let transform = frame.transform(mask.transform, &mask.animations);
                    let mask_bone = if layer
                        .rig_attachment
                        .as_ref()
                        .is_some_and(|a| a.mask_space == RigMaskSpace::Bone)
                    {
                        bone
                    } else {
                        Affine2D::identity()
                    };
                    projected(
                        mask_bone.compose(transform_matrix(transform)),
                        projection,
                        bone_channels(transform).singular(),
                        transform.opacity,
                        &format!("{path}.mask"),
                        frame,
                    )
                })
                .transpose()?
        };
        Ok(EvaluatedRigLayer { source, mask })
    }
}

pub(crate) fn visual_work(view: VisualView<'_>) -> u128 {
    view.rig
        .map_or(0, |rig| rig.bones.len() as u128 + view.layers.len() as u128)
}

#[cfg(test)]
#[path = "rig_tests.rs"]
mod tests;
