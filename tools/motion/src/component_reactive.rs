//! Specialize only component instance paths whose local motion depends on global audio.
use crate::{Composition, Element, Fps, MotionComponent, Scene, analysis_budget::AnalysisBudget};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const MAX_COMPONENT_BYTES: usize = 64 * 1024 * 1024;

struct ByteCounter(usize);
impl std::io::Write for ByteCounter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("component byte count overflow"))?;
        if self.0 > MAX_COMPONENT_BYTES {
            return Err(std::io::Error::other("component bytes exceed 64 MiB"));
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) struct Graph {
    definitions: BTreeMap<String, MotionComponent>,
    sizes: BTreeMap<String, usize>,
    total_bytes: usize,
    total_layers: usize,
    reactive: BTreeSet<String>,
}

/// Track which parameter-expanded definition each generated reactive copy uses.
#[derive(Debug)]
pub(crate) struct Specialized {
    pub envelopes: BTreeMap<String, Vec<f64>>,
    pub variants: BTreeMap<String, String>,
}

struct Estimate {
    points: usize,
    bytes: usize,
    layers: usize,
    components: usize,
}

fn estimate_elements(
    estimate: &mut Estimate,
    elements: &[Element],
    duration: u32,
) -> Result<(), String> {
    for element in elements {
        let mut points = element
            .animate
            .len()
            .checked_mul(2)
            .ok_or("animation point count overflow")?;
        for track in &element.keyframes {
            points = points
                .checked_add(track.points.len())
                .ok_or("animation point count overflow")?;
        }
        // Motion presets contribute at most three two-key tracks per entrance/exit.
        for kind in [
            element.enter.as_ref().map(|value| value.kind.as_str()),
            element.exit.as_ref().map(|value| value.kind.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            let extra = match kind {
                "none" => 0,
                "fade" => 2,
                "slide_up" | "slide_down" | "slide_left" | "slide_right" => 4,
                _ => 6,
            };
            points = points
                .checked_add(extra)
                .ok_or("animation point count overflow")?;
        }
        if element.reactive.is_some() {
            points = points
                .checked_add(duration as usize)
                .ok_or("reactive point count overflow")?;
        }
        estimate.points = estimate
            .points
            .checked_add(points)
            .ok_or("reactive point count overflow")?;
    }
    if estimate.points > rve_scene::ResourceLimits::default().max_keyframes {
        return Err("component reactive keyframes exceed scene resource limit".into());
    }
    Ok(())
}

/// Validate root and non-reactive definitions before analyzing a root-only scene.
pub(crate) fn preflight_scene(composition: &Composition, scene: &Scene) -> Result<(), String> {
    let limits = rve_scene::ResourceLimits::default();
    if composition.components.len() > limits.max_compositions {
        return Err("component count exceeds scene resource limit".into());
    }
    let mut estimate = Estimate {
        points: 0,
        bytes: 0,
        layers: scene.elements.len(),
        components: composition.components.len(),
    };
    estimate_elements(&mut estimate, &scene.elements, scene.duration_frames)?;
    for component in &composition.components {
        estimate.layers = estimate
            .layers
            .checked_add(component.elements.len())
            .ok_or("component layers overflow")?;
        estimate_elements(
            &mut estimate,
            &component.elements,
            component.duration_frames,
        )?;
    }
    if estimate.layers > limits.max_layers {
        return Err("scene layers exceed resource limit".into());
    }
    Ok(())
}

impl Graph {
    pub(crate) fn new(composition: &Composition) -> Result<Self, String> {
        let limits = rve_scene::ResourceLimits::default();
        if composition.components.len() > limits.max_compositions {
            return Err("component count exceeds scene resource limit".into());
        }
        let mut definitions = BTreeMap::new();
        let mut sizes = BTreeMap::new();
        let mut total_bytes = 0_usize;
        let mut total_layers = 0_usize;
        for component in &composition.components {
            let mut size = ByteCounter(0);
            serde_json::to_writer(&mut size, component)
                .map_err(|error| format!("component size: {error}"))?;
            total_bytes = total_bytes
                .checked_add(size.0)
                .ok_or("component bytes overflow")?;
            total_layers = total_layers
                .checked_add(component.elements.len())
                .ok_or("component layers overflow")?;
            if total_bytes > MAX_COMPONENT_BYTES || total_layers > limits.max_layers {
                return Err("component definitions exceed scene resource limit".into());
            }
            sizes.insert(component.id.clone(), size.0);
            if definitions
                .insert(component.id.clone(), component.clone())
                .is_some()
            {
                return Err(format!("duplicate component id `{}`", component.id));
            }
        }
        let mut reactive = BTreeSet::new();
        let mut completed = BTreeSet::new();
        for id in definitions.keys() {
            visit(
                id,
                &definitions,
                &mut Vec::new(),
                &mut completed,
                &mut reactive,
            )?;
        }
        Ok(Self {
            definitions,
            sizes,
            total_bytes,
            total_layers,
            reactive,
        })
    }

    pub(crate) fn scene_uses_audio(&self, scene: &Scene) -> bool {
        scene
            .elements
            .iter()
            .any(|e| e.reactive.is_some() || self.child_is_reactive(e))
    }

    fn child_is_reactive(&self, element: &Element) -> bool {
        element.kind == "component"
            && element
                .component
                .as_ref()
                .is_some_and(|id| self.reactive.contains(id))
    }

    /// Bound all eventual clones and envelopes before any WAV input is captured.
    pub(crate) fn preflight(&self, scene: &Scene) -> Result<(), String> {
        let limits = rve_scene::ResourceLimits::default();
        let mut estimate = Estimate {
            points: 0,
            bytes: self.total_bytes,
            layers: self
                .total_layers
                .checked_add(scene.elements.len())
                .ok_or("component layers overflow")?,
            components: self.definitions.len(),
        };
        if estimate.layers > limits.max_layers {
            return Err("component layers exceed scene resource limit".into());
        }
        estimate_elements(&mut estimate, &scene.elements, scene.duration_frames)?;
        for definition in self.definitions.values() {
            estimate_elements(
                &mut estimate,
                &definition.elements,
                definition.duration_frames,
            )?;
        }
        fn variant(
            graph: &Graph,
            original: &str,
            depth: usize,
            estimate: &mut Estimate,
        ) -> Result<(), String> {
            let limits = rve_scene::ResourceLimits::default();
            if depth > limits.max_composition_depth {
                return Err("component reactive nesting exceeds scene limit".into());
            }
            let definition = graph
                .definitions
                .get(original)
                .ok_or("unknown reactive component")?;
            estimate.components = estimate
                .components
                .checked_add(1)
                .ok_or("component count overflow")?;
            estimate.layers = estimate
                .layers
                .checked_add(definition.elements.len())
                .ok_or("component layers overflow")?;
            estimate.bytes = estimate
                .bytes
                .checked_add(*graph.sizes.get(original).ok_or("missing component size")?)
                .and_then(|bytes| bytes.checked_add(128))
                .ok_or("component bytes overflow")?;
            if estimate.components > limits.max_compositions
                || estimate.layers > limits.max_layers
                || estimate.bytes > MAX_COMPONENT_BYTES
            {
                return Err("component reactive variants exceed scene resource limit".into());
            }
            estimate_elements(estimate, &definition.elements, definition.duration_frames)?;
            for element in &definition.elements {
                if graph.child_is_reactive(element) {
                    variant(
                        graph,
                        element.component.as_deref().ok_or("missing component")?,
                        depth + 1,
                        estimate,
                    )?;
                }
            }
            Ok(())
        }
        for element in &scene.elements {
            if self.child_is_reactive(element) {
                variant(
                    self,
                    element.component.as_deref().ok_or("missing component")?,
                    1,
                    &mut estimate,
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn specialize(
        &self,
        isolated: &mut Composition,
        analysis: &mut AnalysisBudget,
        analysis_root: &Path,
        analysis_path: Option<&str>,
        scene_start: u64,
    ) -> Result<Specialized, String> {
        let scene = isolated.scenes.first().ok_or("missing isolated scene")?;
        self.preflight(scene)?;
        let root_count = scene
            .elements
            .iter()
            .filter(|element| element.reactive.is_some())
            .count();
        let points = (scene.duration_frames as usize)
            .checked_mul(root_count)
            .ok_or("reactive keyframe budget overflow")?;
        if points > rve_scene::ResourceLimits::default().max_keyframes {
            return Err("reactive keyframes exceed scene resource limit".into());
        }
        let layers = self
            .total_layers
            .checked_add(scene.elements.len())
            .ok_or("component layers overflow")?;
        if layers > rve_scene::ResourceLimits::default().max_layers {
            return Err("component layers exceed scene resource limit".into());
        }
        let mut state = Variants {
            graph: self,
            analysis,
            analysis_root,
            analysis_path,
            fps: isolated.fps,
            scene_start,
            scene_duration: scene.duration_frames,
            components: isolated.components.clone(),
            used: isolated.components.iter().map(|c| c.id.clone()).collect(),
            envelopes: BTreeMap::new(),
            variants: BTreeMap::new(),
            points,
            bytes: self.total_bytes,
            layers,
            next: 0,
        };
        // Unused templates are still validated, but only reachable specialized variants receive audio.
        for component in &isolated.components {
            let count = component
                .elements
                .iter()
                .filter(|e| e.reactive.is_some())
                .count();
            if count > 0 {
                state.add_envelope(&component.id, component.duration_frames, count, None)?;
            }
        }
        let scene = isolated
            .scenes
            .first_mut()
            .ok_or("missing isolated scene")?;
        for element in &mut scene.elements {
            if self.child_is_reactive(element) {
                let base = i128::from(element.start_frame.unwrap_or(0))
                    - i128::from(element.playback_start_frame.unwrap_or(0));
                let id = element.component.as_deref().ok_or("missing component")?;
                element.component = Some(state.variant(id, base, 1)?);
            }
        }
        isolated.components = state.components;
        Ok(Specialized {
            envelopes: state.envelopes,
            variants: state.variants,
        })
    }
}

fn visit(
    id: &str,
    definitions: &BTreeMap<String, MotionComponent>,
    stack: &mut Vec<String>,
    done: &mut BTreeSet<String>,
    reactive: &mut BTreeSet<String>,
) -> Result<bool, String> {
    if done.contains(id) {
        return Ok(reactive.contains(id));
    }
    if stack.iter().any(|item| item == id) {
        return Err(format!("component cycle at `{id}`"));
    }
    if stack.len() >= rve_scene::ResourceLimits::default().max_composition_depth {
        return Err("component nesting exceeds scene limit".into());
    }
    let component = definitions
        .get(id)
        .ok_or_else(|| format!("unknown component `{id}`"))?;
    stack.push(id.to_owned());
    let mut uses = component
        .elements
        .iter()
        .any(|element| element.reactive.is_some());
    for element in &component.elements {
        if element.kind == "component" {
            let child = element
                .component
                .as_deref()
                .ok_or("component element needs a component id")?;
            uses |= visit(child, definitions, stack, done, reactive)?;
        }
    }
    stack.pop();
    done.insert(id.to_owned());
    if uses {
        reactive.insert(id.to_owned());
    }
    Ok(uses)
}

struct Variants<'a> {
    graph: &'a Graph,
    analysis: &'a mut AnalysisBudget,
    analysis_root: &'a Path,
    analysis_path: Option<&'a str>,
    fps: Fps,
    scene_start: u64,
    scene_duration: u32,
    components: Vec<MotionComponent>,
    used: BTreeSet<String>,
    envelopes: BTreeMap<String, Vec<f64>>,
    variants: BTreeMap<String, String>,
    points: usize,
    bytes: usize,
    layers: usize,
    next: usize,
}
impl Variants<'_> {
    fn add_envelope(
        &mut self,
        id: &str,
        duration: u32,
        count: usize,
        base: Option<i128>,
    ) -> Result<(), String> {
        let added = (duration as usize)
            .checked_mul(count)
            .ok_or("reactive keyframe budget overflow")?;
        self.points = self
            .points
            .checked_add(added)
            .ok_or("reactive keyframe budget overflow")?;
        if self.points > rve_scene::ResourceLimits::default().max_keyframes {
            return Err("component reactive keyframes exceed scene resource limit".into());
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(duration as usize)
            .map_err(|error| error.to_string())?;
        values.resize(duration as usize, 0.0);
        if let Some(base) = base {
            // Hold boundary values outside the scene so fractional samples match root tracks.
            let first = 0_i128.max(-base).min(i128::from(duration));
            let end = i128::from(duration)
                .min(i128::from(self.scene_duration) - base)
                .max(first);
            if first < end {
                let local =
                    u64::try_from(base + first).map_err(|_| "component reactive clock overflow")?;
                let absolute = self
                    .scene_start
                    .checked_add(local)
                    .ok_or("component reactive clock overflow")?;
                let count =
                    u32::try_from(end - first).map_err(|_| "component reactive window overflow")?;
                let window = self.analysis.window(
                    self.analysis_root,
                    self.analysis_path
                        .ok_or("missing component analysis audio")?,
                    self.fps,
                    absolute,
                    count,
                )?;
                let first =
                    usize::try_from(first).map_err(|_| "component reactive window overflow")?;
                let first_value = *window.first().ok_or("empty reactive window")?;
                values[..first].fill(first_value);
                values[first..first + window.len()].copy_from_slice(&window);
                values[first + window.len()..].fill(*window.last().ok_or("empty reactive window")?);
            }
        }
        self.envelopes.insert(id.to_owned(), values);
        Ok(())
    }
    fn variant(&mut self, original: &str, base: i128, depth: usize) -> Result<String, String> {
        let limits = rve_scene::ResourceLimits::default();
        if depth > limits.max_composition_depth {
            return Err("component reactive nesting exceeds scene limit".into());
        }
        if self.components.len() >= limits.max_compositions {
            return Err("component reactive variants exceed scene limit".into());
        }
        let source = self
            .graph
            .definitions
            .get(original)
            .ok_or("unknown reactive component")?;
        self.bytes = self
            .bytes
            .checked_add(
                *self
                    .graph
                    .sizes
                    .get(original)
                    .ok_or("missing component size")?,
            )
            .and_then(|bytes| bytes.checked_add(128))
            .ok_or("component bytes overflow")?;
        self.layers = self
            .layers
            .checked_add(source.elements.len())
            .ok_or("component layers overflow")?;
        if self.bytes > MAX_COMPONENT_BYTES || self.layers > limits.max_layers {
            return Err("component reactive variants exceed scene resource limit".into());
        }
        let mut component = self
            .graph
            .definitions
            .get(original)
            .ok_or("unknown reactive component")?
            .clone();
        let name = loop {
            let name = format!("rve-reactive-{}", self.next);
            self.next = self.next.checked_add(1).ok_or("component id overflow")?;
            if self.used.insert(name.clone()) {
                break name;
            }
        };
        self.variants.insert(name.clone(), original.to_owned());
        component.id = name.clone();
        for element in &mut component.elements {
            if self.graph.child_is_reactive(element) {
                let offset = i128::from(element.start_frame.unwrap_or(0))
                    - i128::from(element.playback_start_frame.unwrap_or(0));
                let child_base = base
                    .checked_add(offset)
                    .ok_or("component reactive clock overflow")?;
                let id = element.component.as_deref().ok_or("missing component")?;
                element.component = Some(self.variant(id, child_base, depth + 1)?);
            }
        }
        let count = component
            .elements
            .iter()
            .filter(|e| e.reactive.is_some())
            .count();
        if count > 0 {
            self.add_envelope(&name, component.duration_frames, count, Some(base))?;
        }
        if self.components.len() >= limits.max_compositions {
            return Err("component reactive variants exceed scene limit".into());
        }
        self.components.push(component);
        Ok(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Composition {
        serde_json::from_value(json!({"format_version":1,"name":"graph","width":16,"height":16,
            "fps":{"numerator":30,"denominator":1},"background":"#000000",
            "theme":{"text":"#ffffff","accent":"#ffffff","muted":"#ffffff"},"font":{"path":"font.ttf","family":"test"},
            "components":[{"id":"unused","width":8,"height":8,"duration_frames":4,"elements":[
                {"id":"box","kind":"rect","x":0,"y":0,"width":4,"height":4,"reactive":{"property":"scale_x"}}]}],
            "scenes":[{"id":"scene","duration_frames":4,"elements":[{"id":"plain","kind":"rect","x":0,"y":0,"width":4,"height":4}]}]})).unwrap()
    }

    #[test]
    fn unused_reactive_definitions_and_graph_budgets_are_bounded() {
        let mut input = fixture();
        let graph = Graph::new(&input).unwrap();
        assert!(!graph.scene_uses_audio(&input.scenes[0]));
        let mut analysis = AnalysisBudget::new(0, 0);
        let values = graph
            .specialize(&mut input, &mut analysis, Path::new("."), None, 0)
            .unwrap();
        assert_eq!(values.envelopes["unused"], vec![0.0; 4]);
        assert_eq!(input.components.len(), 1);
        input.components[0].duration_frames = 500_001;
        let duplicate = input.components[0].elements[0].clone();
        input.components[0].elements.push(duplicate);
        let graph = Graph::new(&input).unwrap();
        assert!(
            graph
                .specialize(&mut input, &mut analysis, Path::new("."), None, 0)
                .unwrap_err()
                .contains("keyframes")
        );
        let mut cycle = fixture();
        cycle.components[0].elements[0].kind = "component".into();
        cycle.components[0].elements[0].component = Some("unused".into());
        assert!(Graph::new(&cycle).err().unwrap().contains("cycle"));
    }
}
