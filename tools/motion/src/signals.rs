//! Deterministic, CLI-side signal graphs compiled to editable scene tracks.
//!
//! Evaluation is stateless: a requested frame never depends on prior frames.
//! Compiled tracks preserve values at integer frames; fractional interpolation
//! follows the selected native track mode rather than evaluating the graph.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use rve_scene::{Easing, FrameSample, Property, ResourceLimits};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

const MAX_SIGNALS: usize = 256;
const MAX_BINDINGS: usize = 4096;
const MAX_EVALUATION_WORK: u64 = 8_000_000;
const MAX_SCENE_JSON_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignalGraph {
    pub version: u32,
    pub nodes: Vec<Signal>,
    #[serde(default)]
    pub bindings: Vec<Binding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    pub id: String,
    pub expression: Expression,
}

/// Dependencies are named signals, making cycles and missing references explicit.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Expression {
    Constant {
        value: f64,
    },
    Frame {},
    Time {},
    Variable {
        name: String,
    },
    Reference {
        signal: String,
    },
    Add {
        left: String,
        right: String,
    },
    Subtract {
        left: String,
        right: String,
    },
    Multiply {
        left: String,
        right: String,
    },
    Divide {
        left: String,
        right: String,
    },
    Min {
        left: String,
        right: String,
    },
    Max {
        left: String,
        right: String,
    },
    Negate {
        input: String,
    },
    Abs {
        input: String,
    },
    Lerp {
        from: String,
        to: String,
        progress: String,
    },
    Clamp {
        input: String,
        min: String,
        max: String,
    },
    Ease {
        input: String,
        easing: Easing,
    },
    Sin {
        input: String,
    },
    Cos {
        input: String,
    },
}

impl Expression {
    fn dependencies(&self) -> Vec<&str> {
        match self {
            Self::Constant { .. } | Self::Frame {} | Self::Time {} | Self::Variable { .. } => {
                vec![]
            }
            Self::Reference { signal } => vec![signal],
            Self::Negate { input }
            | Self::Abs { input }
            | Self::Ease { input, .. }
            | Self::Sin { input }
            | Self::Cos { input } => vec![input],
            Self::Add { left, right }
            | Self::Subtract { left, right }
            | Self::Multiply { left, right }
            | Self::Divide { left, right }
            | Self::Min { left, right }
            | Self::Max { left, right } => vec![left, right],
            Self::Lerp { from, to, progress } => vec![from, to, progress],
            Self::Clamp { input, min, max } => vec![input, min, max],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    #[default]
    Linear,
    Step,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// None addresses the root scene; Some addresses a reusable definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<String>,
    pub layer: String,
    pub property: Property,
    pub signal: String,
    #[serde(default)]
    pub interpolation: Interpolation,
}

#[derive(Debug, Clone, Serialize)]
pub struct SignalSummary {
    pub signals: usize,
    pub bindings: usize,
    pub emitted_keyframes: usize,
    pub sampled_frames: u64,
}

/// One native component variant and its resolved per-instance parameters.
#[derive(Debug, Clone)]
pub struct ComponentContext {
    pub original_id: String,
    pub variables: Map<String, Value>,
}

/// Keys are expanded component IDs before the `motion-component-` scene prefix.
pub type ComponentContexts = BTreeMap<String, ComponentContext>;

/// Bind an authored component scope to every expanded native variant of that component.
pub fn remap_scopes(
    graph: &SignalGraph,
    contexts: &ComponentContexts,
) -> Result<SignalGraph, String> {
    if graph.bindings.len() > MAX_BINDINGS
        || contexts.len() > ResourceLimits::default().max_compositions
    {
        return Err("signal bindings or component contexts exceed their limits".into());
    }
    let mut expanded = graph.clone();
    expanded.bindings.clear();
    for binding in &graph.bindings {
        let original = binding
            .composition
            .as_deref()
            .and_then(|scope| scope.strip_prefix("motion-component-"));
        let mut found = false;
        if let Some(original) = original {
            for (variant, context) in contexts {
                if context.original_id == original {
                    if expanded.bindings.len() >= MAX_BINDINGS {
                        return Err("expanded signal binding count exceeds its limit".into());
                    }
                    let mut copy = binding.clone();
                    copy.composition = Some(format!("motion-component-{variant}"));
                    expanded.bindings.push(copy);
                    found = true;
                }
            }
        }
        if !found {
            if expanded.bindings.len() >= MAX_BINDINGS {
                return Err("expanded signal binding count exceeds its limit".into());
            }
            expanded.bindings.push(binding.clone());
        }
    }
    Ok(expanded)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

struct Program<'a> {
    graph: &'a SignalGraph,
    indices: BTreeMap<String, usize>,
    order: Vec<usize>,
}

impl<'a> Program<'a> {
    fn new(graph: &'a SignalGraph) -> Result<Self, String> {
        if graph.version != 1 {
            return Err("signals.version must be 1".into());
        }
        if graph.nodes.is_empty()
            || graph.nodes.len() > MAX_SIGNALS
            || graph.bindings.len() > MAX_BINDINGS
        {
            return Err("signal node or binding count exceeds its limit".into());
        }
        let mut indices = BTreeMap::new();
        for (index, signal) in graph.nodes.iter().enumerate() {
            if !valid_id(&signal.id) || indices.insert(signal.id.clone(), index).is_some() {
                return Err(format!("invalid or duplicate signal id `{}`", signal.id));
            }
            match &signal.expression {
                Expression::Constant { value } if !value.is_finite() => {
                    return Err(format!("signal `{}` has a non-finite constant", signal.id));
                }
                Expression::Variable { name } if !valid_id(name) => {
                    return Err(format!(
                        "signal `{}` has an invalid variable name `{name}`",
                        signal.id
                    ));
                }
                Expression::Ease { easing, .. } => easing
                    .validate()
                    .map_err(|error| format!("signal `{}` easing: {error}", signal.id))?,
                _ => {}
            }
        }
        fn visit(
            index: usize,
            graph: &SignalGraph,
            indices: &BTreeMap<String, usize>,
            states: &mut [u8],
            stack: &mut Vec<usize>,
            order: &mut Vec<usize>,
        ) -> Result<(), String> {
            if states[index] == 2 {
                return Ok(());
            }
            if states[index] == 1 {
                let start = stack.iter().position(|item| *item == index).unwrap_or(0);
                let cycle = stack[start..]
                    .iter()
                    .map(|item| graph.nodes[*item].id.as_str())
                    .chain(std::iter::once(graph.nodes[index].id.as_str()))
                    .collect::<Vec<_>>()
                    .join(" -> ");
                return Err(format!("signal dependency cycle: {cycle}"));
            }
            states[index] = 1;
            stack.push(index);
            for name in graph.nodes[index].expression.dependencies() {
                let child = *indices.get(name).ok_or_else(|| {
                    format!(
                        "signal `{}` references unknown signal `{name}`",
                        graph.nodes[index].id
                    )
                })?;
                visit(child, graph, indices, states, stack, order)?;
            }
            stack.pop();
            states[index] = 2;
            order.push(index);
            Ok(())
        }
        let mut states = vec![0; graph.nodes.len()];
        let mut stack = Vec::new();
        let mut order = Vec::with_capacity(graph.nodes.len());
        for index in 0..graph.nodes.len() {
            visit(index, graph, &indices, &mut states, &mut stack, &mut order)?;
        }
        Ok(Self {
            graph,
            indices,
            order,
        })
    }

    // A binding evaluates only its dependency closure; unrelated nodes may use other scopes.
    fn required(&self, root: usize) -> Vec<usize> {
        let mut marked = vec![false; self.graph.nodes.len()];
        let mut pending = vec![root];
        while let Some(index) = pending.pop() {
            if marked[index] {
                continue;
            }
            marked[index] = true;
            for name in self.graph.nodes[index].expression.dependencies() {
                pending.push(self.indices[name]);
            }
        }
        self.order
            .iter()
            .copied()
            .filter(|index| marked[*index])
            .collect()
    }

    fn sample(
        &self,
        sample: FrameSample,
        fps: (u32, u32),
        variables: &Map<String, Value>,
        local: Option<&Map<String, Value>>,
        required: &[usize],
        values: &mut [f64],
    ) -> Result<(), String> {
        // Keep the rational clock together through all graph evaluations.
        let (fps_numerator, fps_denominator) = fps;
        if fps_numerator == 0 || fps_denominator == 0 {
            return Err("signal frame rate must be positive".into());
        }
        let frame = sample.whole();
        // Build a diagnostic clock only on failure, preserving the old integral-frame messages.
        let frame_label = || {
            if sample.is_integral() {
                frame.to_string()
            } else {
                format!("{frame}+{}/{}", sample.numerator(), sample.denominator())
            }
        };
        for &index in required {
            let signal = &self.graph.nodes[index];
            let get = |name: &str| values[self.indices[name]];
            let value = match &signal.expression {
                Expression::Constant { value } => *value,
                Expression::Frame {} | Expression::Time {} if frame > (1_u64 << 53) => {
                    // Beyond 2^53 adjacent integer frames cannot be represented by f64.
                    return Err(format!(
                        "signal `{}` frame exceeds exact numeric range",
                        signal.id
                    ));
                }
                Expression::Frame {} => numeric_frame(sample)?,
                Expression::Time {} => {
                    numeric_frame(sample)? * f64::from(fps_denominator) / f64::from(fps_numerator)
                }
                Expression::Variable { name } => local
                    .and_then(|scope| scope.get(name))
                    .or_else(|| variables.get(name))
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| {
                        format!(
                            "signal `{}` needs declared finite numeric variable `{name}`",
                            signal.id
                        )
                    })?,
                Expression::Reference { signal } => get(signal),
                Expression::Add { left, right } => get(left) + get(right),
                Expression::Subtract { left, right } => get(left) - get(right),
                Expression::Multiply { left, right } => get(left) * get(right),
                Expression::Divide { left, right } => {
                    let divisor = get(right);
                    if divisor == 0.0 {
                        return Err(format!(
                            "signal `{}` divides by zero at frame {}",
                            signal.id,
                            frame_label()
                        ));
                    }
                    get(left) / divisor
                }
                Expression::Min { left, right } => get(left).min(get(right)),
                Expression::Max { left, right } => get(left).max(get(right)),
                Expression::Negate { input } => -get(input),
                Expression::Abs { input } => get(input).abs(),
                Expression::Lerp { from, to, progress } => {
                    get(from) + (get(to) - get(from)) * get(progress)
                }
                Expression::Clamp { input, min, max } => {
                    let (min, max) = (get(min), get(max));
                    if min > max {
                        return Err(format!(
                            "signal `{}` has inverted clamp bounds at frame {}",
                            signal.id,
                            frame_label()
                        ));
                    }
                    get(input).clamp(min, max)
                }
                Expression::Ease { input, easing } => easing.evaluate(get(input)),
                Expression::Sin { input } => get(input).sin(),
                Expression::Cos { input } => get(input).cos(),
            };
            if !value.is_finite() {
                return Err(format!(
                    "signal `{}` is not finite at frame {}",
                    signal.id,
                    frame_label()
                ));
            }
            values[index] = value;
        }
        Ok(())
    }
}

// Fractional queries must not silently collapse to the neighboring integer at large clocks.
fn numeric_frame(sample: FrameSample) -> Result<f64, String> {
    let whole = sample.whole();
    if whole > (1_u64 << 53) {
        return Err("signal frame exceeds exact numeric range".into());
    }
    let integer = whole as f64;
    if sample.is_integral() {
        return Ok(integer);
    }
    let value = integer + f64::from(sample.numerator()) / f64::from(sample.denominator());
    if whole >= (1_u64 << 53) || value <= integer || value >= integer + 1.0 {
        return Err("signal subframe cannot be retained at this numeric clock".into());
    }
    Ok(value)
}

/// Evaluate a graph at any frame without advancing or retaining mutable state.
pub fn evaluate(
    graph: &SignalGraph,
    frame: u64,
    fps_numerator: u32,
    fps_denominator: u32,
    variables: &Map<String, Value>,
) -> Result<BTreeMap<String, f64>, String> {
    evaluate_sample(
        graph,
        FrameSample::integer(frame),
        fps_numerator,
        fps_denominator,
        variables,
    )
}

/// Evaluate the graph itself at a canonical subframe, rather than interpolating compiled keys.
/// This does not change the existing integer-baked scene-track representation.
pub fn evaluate_sample(
    graph: &SignalGraph,
    sample: FrameSample,
    fps_numerator: u32,
    fps_denominator: u32,
    variables: &Map<String, Value>,
) -> Result<BTreeMap<String, f64>, String> {
    let program = Program::new(graph)?;
    let mut values = vec![0.0; graph.nodes.len()];
    program.sample(
        sample,
        (fps_numerator, fps_denominator),
        variables,
        None,
        &program.order,
        &mut values,
    )?;
    Ok(graph
        .nodes
        .iter()
        .enumerate()
        .map(|(index, signal)| (signal.id.clone(), values[index]))
        .collect())
}

struct Target {
    composition: Option<usize>,
    layer: usize,
    signal: usize,
    duration: u64,
    frame_offset: u64,
    property: Property,
    interpolation: Interpolation,
    required: Vec<usize>,
    scope_variables: Option<String>,
}

fn array<'a>(value: &'a Value, name: &str) -> Result<&'a Vec<Value>, String> {
    value
        .get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("scene {name} must be an array"))
}

fn existing_keyframes(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().fold(0usize, |sum, item| {
            sum.saturating_add(existing_keyframes(item))
        }),
        Value::Object(map) => map.iter().fold(0usize, |sum, (name, item)| {
            // Count every keyframe array conservatively before allocating new tracks.
            sum.saturating_add(if name == "keyframes" {
                item.as_array().map_or(0, Vec::len)
            } else {
                0
            })
            .saturating_add(existing_keyframes(item))
        }),
        _ => 0,
    }
}

// Count serialized keys before retaining them; JSON object allocation is much larger than the wire form.
struct ByteBudget {
    used: usize,
    limit: usize,
}
impl ByteBudget {
    fn charge(&mut self, bytes: usize) -> io::Result<()> {
        self.used = self
            .used
            .checked_add(bytes)
            .filter(|total| *total <= self.limit)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "signal scene exceeds JSON byte limit",
                )
            })?;
        Ok(())
    }
}
impl Write for ByteBudget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.charge(bytes.len())?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Serialize)]
struct WireEasing<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
}
#[derive(Serialize)]
struct WireKey<'a> {
    frame: u64,
    value: f64,
    easing: WireEasing<'a>,
}

/// Append tracks transactionally. Only a fully validated scene replaces `scene`.
pub fn apply(
    scene: &mut Value,
    graph: &SignalGraph,
    variables: &Map<String, Value>,
) -> Result<SignalSummary, String> {
    apply_with_offset(scene, graph, variables, 0)
}

/// Resolve variant-scoped variables while retaining the root scene clock.
pub fn apply_with_contexts(
    scene: &mut Value,
    graph: &SignalGraph,
    variables: &Map<String, Value>,
    contexts: &ComponentContexts,
) -> Result<SignalSummary, String> {
    apply_with_offset_and_contexts(scene, graph, variables, 0, contexts)
}

/// Select only bindings whose exact scoped targets are present in one scene.
/// The caller checks the union of returned source indices across every scene.
pub fn select_for_scene(graph: &SignalGraph, scene: &Value) -> (SignalGraph, Vec<usize>) {
    let mut selected = graph.clone();
    selected.bindings.clear();
    let mut indices = Vec::new();
    for (index, binding) in graph.bindings.iter().enumerate() {
        let owner = match &binding.composition {
            Some(id) => scene
                .get("compositions")
                .and_then(Value::as_array)
                .and_then(|items| {
                    items
                        .iter()
                        .find(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str()))
                }),
            None => Some(scene),
        };
        if owner
            .and_then(|value| value.get("layers"))
            .and_then(Value::as_array)
            .is_some_and(|layers| {
                layers.iter().any(|layer| {
                    layer.get("id").and_then(Value::as_str) == Some(binding.layer.as_str())
                })
            })
        {
            selected.bindings.push(binding.clone());
            indices.push(index);
        }
    }
    (selected, indices)
}

/// In isolated timeline clips, ordinary root layers still use the global scene clock.
pub fn apply_with_offset(
    scene: &mut Value,
    graph: &SignalGraph,
    variables: &Map<String, Value>,
    root_frame_offset: u64,
) -> Result<SignalSummary, String> {
    apply_with_offset_and_contexts(
        scene,
        graph,
        variables,
        root_frame_offset,
        &ComponentContexts::new(),
    )
}

/// Compile signal tracks using root globals and each expanded component's local values.
pub fn apply_with_offset_and_contexts(
    scene: &mut Value,
    graph: &SignalGraph,
    variables: &Map<String, Value>,
    root_frame_offset: u64,
    contexts: &ComponentContexts,
) -> Result<SignalSummary, String> {
    let bytes = super::bounded_json_bytes(scene, false, MAX_SCENE_JSON_BYTES)
        .map_err(|e| format!("scene serialization: {e}"))?;
    let mut budget = ByteBudget {
        used: bytes.len(),
        limit: MAX_SCENE_JSON_BYTES,
    };
    let parsed = rve_scene::parse_scene_bytes(&bytes).map_err(|e| format!("invalid scene: {e}"))?;
    parsed
        .validate()
        .map_err(|e| format!("invalid scene: {e:?}"))?;
    let program = Program::new(graph)?;
    let limits = ResourceLimits::default();
    let mut seen = BTreeSet::new();
    let mut targets = Vec::with_capacity(graph.bindings.len());
    let mut frame_total = 0u64;
    let mut evaluation_work = 0u64;
    for binding in &graph.bindings {
        if !valid_id(&binding.layer) || binding.composition.as_ref().is_some_and(|id| !valid_id(id))
        {
            return Err("signal binding has an invalid scope or layer id".into());
        }
        if !seen.insert((
            binding.composition.clone(),
            binding.layer.clone(),
            binding.property,
        )) {
            return Err(format!("duplicate signal binding on `{}`", binding.layer));
        }
        let (owner, composition) = match &binding.composition {
            Some(id) => {
                let definitions = array(scene, "compositions")?;
                let index = definitions
                    .iter()
                    .position(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str()))
                    .ok_or_else(|| {
                        format!("signal binding references unknown composition `{id}`")
                    })?;
                (&definitions[index], Some(index))
            }
            None => (&*scene, None),
        };
        let owner_duration = owner
            .get("duration_frames")
            .and_then(Value::as_u64)
            .ok_or("signal owner duration is missing")?;
        let layers = array(owner, "layers")?;
        let layer = layers
            .iter()
            .position(|item| item.get("id").and_then(Value::as_str) == Some(binding.layer.as_str()))
            .ok_or_else(|| {
                format!(
                    "signal binding references unknown layer `{}`",
                    binding.layer
                )
            })?;
        let timeline = layers[layer]
            .get("timeline")
            .filter(|value| !value.is_null());
        let local_duration = timeline
            .and_then(|value| value.get("stages"))
            .and_then(Value::as_array)
            .and_then(|stages| stages.last())
            .and_then(|stage| stage.get("mapping"))
            .and_then(|mapping| mapping.get("duration_frames"))
            .and_then(Value::as_u64);
        let duration = local_duration.unwrap_or(owner_duration);
        let frame_offset = if composition.is_none() && timeline.is_none() {
            root_frame_offset
        } else {
            0
        };
        let property = serde_json::to_value(binding.property).map_err(|e| e.to_string())?;
        if layers[layer]
            .get("animations")
            .and_then(Value::as_array)
            .is_some_and(|tracks| {
                tracks
                    .iter()
                    .any(|track| track.get("property") == Some(&property))
            })
        {
            return Err(format!(
                "signal binding conflicts with an existing animation on `{}`",
                binding.layer
            ));
        }
        let signal = *program
            .indices
            .get(binding.signal.as_str())
            .ok_or_else(|| format!("binding references unknown signal `{}`", binding.signal))?;
        frame_total = frame_total
            .checked_add(duration)
            .ok_or("signal frame count overflow")?;
        let required = program.required(signal);
        let active_nodes =
            u64::try_from(required.len()).map_err(|_| "signal node count overflow")?;
        evaluation_work = evaluation_work
            .checked_add(
                duration
                    .checked_mul(active_nodes)
                    .ok_or("signal evaluation work overflow")?,
            )
            .ok_or("signal evaluation work overflow")?;
        let scope_variables = binding
            .composition
            .as_deref()
            .and_then(|id| id.strip_prefix("motion-component-"))
            .filter(|id| contexts.contains_key(*id))
            .map(str::to_owned);
        targets.push(Target {
            composition,
            layer,
            signal,
            duration,
            frame_offset,
            property: binding.property,
            interpolation: binding.interpolation,
            required,
            scope_variables,
        });
    }
    let existing = existing_keyframes(scene);
    if existing > limits.max_keyframes {
        return Err("signal tracks exceed the aggregate scene keyframe limit".into());
    }
    if evaluation_work > MAX_EVALUATION_WORK {
        return Err("signal graph evaluation work limit exceeded".into());
    }
    let mut staged = Vec::with_capacity(targets.len());
    let mut emitted = 0usize;
    for target in &targets {
        // Account for the track header, array separators and an inserted animations field.
        budget.charge(160).map_err(|error| error.to_string())?;
        let mut values = vec![0.0; graph.nodes.len()];
        let mut keys: Vec<(u64, f64)> = Vec::new();
        let local = target
            .scope_variables
            .as_ref()
            .and_then(|id| contexts.get(id))
            .map(|context| &context.variables);
        let easing = match target.interpolation {
            Interpolation::Linear => "linear",
            Interpolation::Step => "step",
        };
        for frame in 0..target.duration {
            let source_frame = frame
                .checked_add(target.frame_offset)
                .ok_or("signal frame offset overflow")?;
            program.sample(
                FrameSample::integer(source_frame),
                (parsed.fps.numerator, parsed.fps.denominator),
                variables,
                local,
                &target.required,
                &mut values,
            )?;
            let value = values[target.signal];
            if value.abs() > limits.max_abs_coordinate
                || (target.property == Property::Opacity && !(0.0..=1.0).contains(&value))
            {
                return Err(format!("signal output is out of range at frame {frame}"));
            }
            if matches!(target.interpolation, Interpolation::Step)
                && keys
                    .last()
                    .is_some_and(|(_, previous)| previous.to_bits() == value.to_bits())
            {
                continue;
            }
            // The scene limit applies to retained keys, not the potentially much larger
            // number of samples; repeated step values do not allocate a keyframe.
            if existing.saturating_add(emitted).saturating_add(keys.len()) >= limits.max_keyframes {
                return Err("signal tracks exceed the aggregate scene keyframe limit".into());
            }
            let key = WireKey {
                frame,
                value,
                easing: WireEasing { kind: easing },
            };
            serde_json::to_writer(&mut budget, &key)
                .map_err(|error| format!("signal keyframe budget: {error}"))?;
            budget.charge(1).map_err(|error| error.to_string())?;
            keys.push((frame, value));
        }
        if keys.is_empty() {
            return Err("signal owner duration must be positive".into());
        }
        // A constant output needs only one key; its value is held on both sides.
        if keys
            .iter()
            .all(|(_, value)| value.to_bits() == keys[0].1.to_bits())
        {
            keys.truncate(1);
        }
        emitted = emitted
            .checked_add(keys.len())
            .ok_or("signal keyframe count overflow")?;
        staged.push(json!({ "property": target.property, "keyframes": keys.into_iter().map(|(frame,value)| json!({"frame":frame,"value":value,"easing":{"type":easing}})).collect::<Vec<_>>() }));
    }
    let mut output = scene.clone();
    for (target, track) in targets.iter().zip(staged) {
        let owner = match target.composition {
            Some(index) => output
                .get_mut("compositions")
                .and_then(Value::as_array_mut)
                .and_then(|items| items.get_mut(index))
                .ok_or("signal composition disappeared")?,
            None => &mut output,
        };
        let layer = owner
            .get_mut("layers")
            .and_then(Value::as_array_mut)
            .and_then(|items| items.get_mut(target.layer))
            .and_then(Value::as_object_mut)
            .ok_or("signal layer disappeared")?;
        let animations = layer
            .entry("animations")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or("signal layer animations must be an array")?;
        animations.push(track);
    }
    let bytes = super::bounded_json_bytes(&output, false, MAX_SCENE_JSON_BYTES)
        .map_err(|e| format!("signal scene serialization: {e}"))?;
    let final_scene =
        rve_scene::parse_scene_bytes(&bytes).map_err(|e| format!("signal scene parse: {e}"))?;
    final_scene
        .validate()
        .map_err(|e| format!("signal scene validation: {e:?}"))?;
    *scene = output;
    Ok(SignalSummary {
        signals: graph.nodes.len(),
        bindings: targets.len(),
        emitted_keyframes: emitted,
        sampled_frames: frame_total,
    })
}
