# Motion signals

The native Motion CLI compiler can resolve a versioned scalar signal graph and
compile its bindings into editable scene animation tracks. This is a Rust
composition feature, not a JavaScript runtime or a claim of Motion Canvas API
or rendered-pixel parity. The existing MCP-facing compiler remains frozen.

Add a `signals` object to a CLI Motion document:

```json
{
  "version": 1,
  "nodes": [
    {"id":"frame", "expression":{"op":"frame"}},
    {"id":"speed", "expression":{"op":"variable", "name":"speed"}},
    {"id":"distance", "expression":{"op":"multiply", "left":"frame", "right":"speed"}},
    {"id":"origin", "expression":{"op":"constant", "value":120.0}},
    {"id":"position", "expression":{"op":"add", "left":"origin", "right":"distance"}}
  ],
  "bindings": [
    {"layer":"headline", "property":"x", "signal":"position", "interpolation":"linear"}
  ]
}
```

The example's `speed` must be a declared numeric Motion variable. The CLI's
validated default and any validated override supply its value. A component's
own resolved variables shadow root variables when its scoped binding is sampled.
Direct Rust callers pass resolved values and optional component contexts to the
signal API.

## Direct integer and subframe queries

`rve signal-sample GRAPH.json --frame 12 --subframe-numerator 1
--subframe-denominator 2 --fps-numerator 30 --variables values.json` evaluates
the graph itself at canonical frame 12½. `GRAPH.json` contains the signal
graph object shown above, not a whole Motion composition containing a
`signals` field. `values.json` is an optional object of already resolved
numeric variable values, for example `{"speed": 2}`. This standalone route
does not resolve composition defaults, parameter variants or component-local
scopes and does not apply the graph's bindings to a scene.

The Rust counterpart is `signals::evaluate_sample(graph, FrameSample, ...)`;
existing `evaluate(graph, integer_frame, ...)` callers retain their integral
semantics. Canonical rational frame validation precedes the direct graph's
`f64` arithmetic. A fraction that collapses to an adjacent integer at a large
clock is rejected rather than silently sampled at that integer. Trigonometric results may differ across platforms.

The response labels its scope `direct_signal_graph`, preserves the whole-frame
counter as a decimal string, and explicitly reports that bindings were not
applied and compiled-track fractional equivalence was not established. Queries
do not edit a project or render media. The existing compiler still bakes graph
values at integer frames; this inspection route does not complete nonlinear
subframe rendering or motion-blur acceptance. 

## Nodes and editable bindings

A node has a stable ASCII ID and one expression. Available expressions are
`constant`, `frame`, `time` (seconds), `variable`, `reference`, `add`,
`subtract`, `multiply`, `divide`, `min`, `max`, `negate`, `abs`, `lerp`,
`clamp`, `ease`, `sin`, and `cos`. Binary operations use `left` and `right`;
unary operations use `input`; references use `signal`; `lerp` uses `from`,
`to`, `progress`; `clamp` uses `input`, `min`, `max`. Those fields name other
nodes, not raw numeric literals. An `ease` node has `input` and a native scene
`easing` object, for example `{"type":"cubic_bezier","x1":0.42,"y1":0,"x2":0.58,"y2":1}`.
Native spring, step, elastic and bounce easing objects are also accepted.
Trigonometric values use the platform Rust math implementation; bit-identical
results across architectures have not been established. `frame` and `time`
report an error beyond frame 2^53, where f64 cannot distinguish adjacent frames.

A binding addresses a layer ID and one scalar property: `x`, `y`, `scale_x`,
`scale_y`, `rotation_degrees`, or `opacity`. Omit `composition` to address a
root layer, or set it to a reusable scene composition ID to address a layer in
that definition. A definition binding is shared by its instances, but each
instance samples its own composition clock. Motion component definitions are
authored as `motion-component-<component id>` scopes; parameter expansion
duplicates that binding onto every generated variant with its own resolved
component values. Bindings to
one property must be unique and cannot replace existing authored tracks.

Bindings use the same clock as native transform animation: owner frames for a
layer without a timeline, and mapped local frames for a layer with a timeline.
For a multi-scene timeline export, isolated root layers without a timeline use
their scene's global start offset; reusable definitions and timeline-mapped
layers remain local. A timeline binding samples the final mapping stage's local
duration, independently of its owner's duration. Native scene validation uses
that local duration as the animation track's permitted range.

Each bound output is evaluated at every integer frame in its track clock and
converted to native keys. `linear` interpolates those samples; `step` holds
each sample until the next changed value. Constant outputs use one key. This
establishes an intended integer-frame sampling contract only: nonlinear graph
behavior between frames, motion-blur subframes and reference implementation
numerics still need separate validation. Evaluate the graph directly for a
stateless value at a requested frame; no previous playback history is needed.

The entire graph is checked for invalid dependencies and cycles, while each
binding evaluates only the nodes reachable from its chosen signal. A numeric
variable is required only in the scope of a binding that actually uses it.

Graph declarations are bounded to 256 nodes and 4096 bindings after variant
expansion. Total emitted
track candidates must fit the native scene keyframe budget, and evaluation
work is limited to eight million required-node evaluations per call. Each key's
serialized size is charged before it is retained; input and resulting scene
JSON are limited to 16 MiB. Track overhead and candidate counts are conservative,
so an output can be rejected before a later constant-key reduction would shrink
it. Duplicate IDs,
unknown dependencies, cycles, non-finite values, division by zero, inverted
clamp bounds, invalid opacity, source-track collisions and unknown targets
produce explicit errors before replacing the input scene. The keyframe count
preflight conservatively counts existing JSON `keyframes` arrays. No file is
written by the signal evaluator itself.

Changing a component parameter after compiling requires recompilation; interactive per-instance overrides in an already compiled
scene are not implemented.
