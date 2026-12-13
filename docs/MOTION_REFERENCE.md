# Motion document reference

The one-page index of what a motion document can express. It is the first file
to read before authoring, and the only place that lists every field. Longer
explanations live in [MOTION.md](MOTION.md) and the linked documents.

`rve motion reference` prints this page; `rve motion reference TOPIC` prints
the section whose heading contains TOPIC (for example `layout` or `limits`).
A unit test fails when a public field of the motion types is missing here.

The CLI and typed native compilers emit the current scene schema identified by
`rve_motion::SCENE_VERSION`. The `compile_frozen_agent_with_base` function emits the schema
identified by `rve_motion::FROZEN_AGENT_SCENE_VERSION`.

## Workflow

```sh
rve motion init project/ --template title --style paper
rve motion inspect project/motion.json          # lint without writing
rve motion compile project/motion.json --output project/scene.json
rve validate project/scene.json
rve preview-sheet project/scene.json --range 0..90 --count 4 --columns 4 --output sheet.png
rve render project/scene.json --output out.mp4 --single-file-pcm   # with an audio_timeline
```

Look at a preview sheet before a full render: position and budget mistakes show
there. `rve validate` passing does not prove a frame can render (see Limits).

## Coordinates and units

- Pixels, origin at the top-left of the canvas, `y` grows downward.
- `rect`, `text`, `image`, `svg`, `video_clip`, `component`, `vector`, `brush`: `x`/`y`
  is the **top-left** corner of the element.
- `circle`: `x`/`y` is the **centre**; `radius` extends from it.
- Frames are integers. Scene-level frames are local to their scene; `camera`
  tracks and `audio_timeline` frames count from the start of the video.
- Colours: a theme token (`text`, `accent`, `muted`, or a key of
  `theme.colors`), `#RRGGBB`, `#RRGGBBAA`, `hsl(...)`, or `[r,g,b,a]` floats.
  Colours inside `effects` are always `[r,g,b,a]` floats.

## Composition

| Field | Meaning |
|---|---|
| `format_version` | Always `1`. |
| `name`, `width`, `height`, `fps` | Canvas dimensions in pixels. `fps` is the frame-rate `numerator` divided by its positive `denominator`. |
| `background` | Canvas colour. |
| `theme` | `text`, `accent`, `muted`; optional `colors`, `durations`, `easings` token maps. |
| `brand_file` | Optional project-relative JSON file supplying default `background`, `theme`, `font`, and `fonts` tokens overridden by explicit composition fields. |
| `beat_sync` | Optional `{ audio, threshold, max_snap_frames }` pass that detects energy onsets in a project-relative WAV file and snaps scene cut boundaries within `±max_snap_frames`. |
| `overrides_file` | Optional project-relative non-destructive overrides JSON (`elements.<id>`, `scenes.<id>`) applied before token resolution so manual edits survive regenerating `motion.json`. CLI `--overrides` layers on top. |
| `font` | Project-relative font file `path` and its `family` name. |
| `fonts` | Optional map of extra named project-relative fonts (for example `bold`, `mono`), referenced by `text` elements via `font`. |
| `scenes` | Ordered scenes; their durations add up to the video. |
| `assets` | Declared PNG/SVG/clip/HDR files (`id`, `path`, `kind`: `png`, `svg`, `clip`, `hdr`). See MOTION.md, "Assets, images and clips". |
| `components`, `component_files` | Reusable nested definitions with their own clock. See MOTION.md, "Components and component files". |
| `camera` | Root camera: `x`, `y`, `zoom`, `roll_degrees`, `keyframes`. Elements then accept `depth`. |
| `rig` | 2D rig owned by the root scene: `bones`, `poses`, `expressions`, `playback`. A component accepts the same field. See Rigs. |
| `audio_timeline` | Audible sound (assets and tracks). See Audio. |
| `audio` | A WAV used only to drive `reactive`; it is not heard. |
| `linked_audio_tracks` | Audio tied to a video clip's window. See MOTION.md, "Assets, images and clips". |

## Scene

| Field | Meaning |
|---|---|
| `id`, `duration_frames`, `events` | Identity and length. Set `duration_frames: "auto"` to compute scene length automatically from element windows, keyframes, events, or referenced WAV/captions (plus optional `auto_duration_tail_frames`, default `15`). Declare named time markers in `events` (`{"hook": 0, "reveal": "1.5s"}`) and reference them as `"@reveal"`, `"@reveal+12"`, or `"@reveal-0.2s"` in any frame field. |
| `elements` | Painted in order; later elements are on top. |
| `transition`, `transition_frames`, `transition_mode` | Incoming transition (`kind`, `frames`, `ease`, `accent`). `0` frames is a hard cut. Set `transition_mode: "preserve_duration"` to emit a non-shortening veil so `audio_timeline` sync never drifts. See Transitions. |
| `camera_drift` | Optional per-scene root camera framing and motion (`focus: [x, y]`, `pan_from_x`, `pan_from_y`, `pan_x`, `pan_y`, `zoom_from`, `zoom_to` in `(0.1, 6.0]`) when no manual root `camera` is authored. Enables close-ups and portrait cuts without repositioning elements. |
| `stagger_frames`, `chains` | Entrance ordering: fixed offset per element, or back-to-back lists of IDs. |
| `exit_stagger_frames`, `exit_chains` | The same for exits. |
| `stacks` | Row/column layout that sets `x`/`y`. See Layout. |
| `flow` | Scheduling tree: `play`, `all`, `chain`, `sequence`, `loop`. See MOTION.md, "Ordering helpers". |
| `captions` | Timed caption lines (`text`, `start_frame`, `end_frame`, `color`, `words`). |

## Element

Fields common to every element:

| Field | Meaning |
|---|---|
| `id`, `kind` | Unique ID; one of the kinds below. |
| `x`, `y` | Position (see Coordinates). Overwritten when the element is in a stack. |
| `color`, `opacity`, `gradient` | Paint. `gradient` is linear or radial with theme-aware stops. A stop pairs an `offset` from 0 to 1 with its colour. |
| `start_frame`, `end_frame` | Visibility window in scene frames; default is the whole scene. |
| `enter`, `exit` | Preset motion at the window's start and end. See Motion. |
| `animate`, `keyframes`, `physics` | Authored tracks (`animate`, `keyframes`) and optional deterministic secondary-motion helper (`physics: { kind: "pendulum"\|"spring_pop", property, base, amplitude, frequency, damping, phase, start_frame, end_frame }`). See Motion. |
| `pivot` | `"center"`: scale and rotation happen about the middle. Vectors need `width` and `height`. |
| `rig_attachment` | `{"bone"}`: the element follows a bone of its owner's `rig`; its `x`/`y` is then an offset from the bone. See Rigs. |
| `rig_playback` | On a `component` instance: replaces the component rig's `playback` for this instance. See Rigs. |
| `effects` | Ordered native effects (`blur`, `glow`, `drop_shadow`, ...). Fields in [EFFECTS.md](EFFECTS.md); budget in Limits. |
| `line_boil` | Held control-point line boil (`path_id`, `drawing_rate_hz`, `amplitude`, `seed`, `point_ids`) for `vector` and `brush` elements. |
| `repeat` | Replay the element's window n more times (needs `end_frame`). |
| `depth` | Distance from the `camera`. |
| `screen_space` | Optional boolean (`true` on root scene elements): pins the element to viewport coordinates so `camera` / `camera_drift` does not pan, zoom or roll it (for HUDs, titles and captions). Cannot combine with `depth` or root `rig_attachment`. |
| `reactive` | Scale driven by the `audio` RMS envelope (`property`, `amount`). |
| `params` | Arguments for a `component` instance. |

Kinds and their own fields:

| `kind` | Fields | Notes |
|---|---|---|
| `text` | `text`, `size`, `max_width`, `align` (`left`\|`center`\|`right`), `font`, `reveal`, `text_motion`, `count` | Wraps at `max_width`; `\n` breaks lines. Optional `align` shifts `x` relative to `max_width` (or `x` directly when `max_width` is omitted). Optional `font` selects a key from `fonts`. |
| `rect` | `width`, `height`, `radius`, `sketch` | `radius` rounds the corners. Optional `sketch` (`true` or `{"roughness", "bowing", "fill_style", "hachure_angle", "hachure_gap", "stroke_width", "stroke_color", "seed"}`) lowers to Rough.js-style double-pass wobbly ink + clipped `hachure`/`cross-hatch`/`solid` fill. |
| `circle` | `radius`, `sketch` | Positioned by its centre; zero vector scan-conversion cost. Supports optional `sketch` hand-drawn mode. |
| `ellipse` | `rx`, `ry` (or `width`, `height`), `outline`, `sketch` | Centered cubic ellipse lowered to `vector`; supports optional `outline: {"color", "width"}` or `sketch` hand-drawn mode. |
| `vector` | `shape`, `width`, `height`, `outline`, `sketch`, `line_boil` | Any path: lines, cubic curves, fill or stroke, reveal and morph. Optional `outline: {"color", "width"}` expands a cel-shaded ink backing behind the fill and automatically mirrors any `rig.expressions` deltas targeting that layer onto its generated `{id}-outline` sibling. Optional `sketch` lowers inline paths to Rough.js-style wobbly ink + clipped hachure fill. Grammar in [VECTOR.md](VECTOR.md). |
| `brush` | `brush`, `line_boil` | Procedural brush stroke with pigment grain, tip hardness and optional reveal. Grammar in [BRUSHES.md](BRUSHES.md). |
| `image`, `svg` | `asset`, `width`, `height`, `fit` | Declared in `assets`. |
| `video_clip` | `asset`, `clip`, `width`, `height` | AV1/MP4. `source_fps` sets the source clock, `source_start_frame` and `source_frames` select its trim, and rational `playback_rate` scales playback speed. |
| `component` | `component`, `playback_start_frame`, `params` | Instance of a reusable definition. |
| `code`, `latex` | `text`, `size`, `highlight_lines`, `highlight_color` | Listings and formulas built from text layers; `code` supports syntax highlighting and 1-based `highlight_lines`. |
| `plot` | `width`, `height`, `x_range`, `y_range`, `function`, `points`, `data_file`, `samples`, `axes`, `grid`, `stroke_width`, `draw_frames` | Mathematical curve plot compiled into native axes, grid and animated vector reveal; accepts inline `points`, `function` or CSV/JSON `data_file`. |
| `bar_chart` | `width`, `height`, `bars`, `data_file`, `max_value`, `stagger_frames`, `duration_frames`, `easing`, `prefix`, `suffix`, `label_size` | Animated horizontal bar chart compiled into native labels, tracks and staggered bars; accepts inline `bars` or CSV/JSON `data_file`. |
| `donut_chart` | `width`, `height`, `slices`, `data_file`, `inner_radius`, `draw_frames`, `center_text`, `center_size`, `label_size`, `legend` | Animated donut or pie (`inner_radius: 0`) chart compiled into native revealed arcs and auto-scaled legend. |
| `table` | `width`, `height`, `headers`, `rows`, `data_file`, `highlight_rows`, `focus_steps`, `stagger_frames`, `size` | Animated comparison table compiled into staggered native row bands, timed `focus_steps` spotlights, and measured text cells. |
| `diagram` | `width`, `height`, `nodes`, `edges`, `mermaid`, `mermaid_file`, `label_size`, `sublabel_size`, `focus_steps`, `stagger_frames`, `draw_frames` | Architecture/flowchart block compiling auto-scaled nodes, border-to-border animated arrow edges, and timed node `focus_steps`; accepts explicit `nodes`/`edges` OR inline `mermaid` / project-relative `mermaid_file` (`.mmd` `flowchart`/`graph`/`sequenceDiagram`) with automatic topological layout. |
| `terminal` | `width`, `height`, `title`, `prompt`, `command`, `type_frames`, `lines`, `line_stagger_frames`, `size` | Framed terminal window with typewriter command reveal, staggered output lines, blinking cursor, and automatic `mono` font when declared. |
| `code_diff` | `width`, `height`, `title`, `lines`, `focus_steps`, `stagger_frames`, `size` | Animated unified code diff panel styling `+`, `-` and `@@` lines with staggered fade bands, timed `focus_steps` spotlights, and automatic `mono` font when declared. |
| `callout` | `width`, `height`, `target`, `box_pos`, `text`, `subtext`, `label_size`, `sublabel_size`, `draw_frames` | Pointed annotation with target dot, animated leader line, and auto-scaled label card. |
| `waveform` | `width`, `height`, `bars`, `source`, `style`, `gap`, `radius`, `seed` | Animated audio waveform bars (`bars` or `mirror`), sampled from a project-relative WAV `source` or deterministic fallback. |
| `particles` | `width`, `height`, `preset`, `count`, `seed`, `colors`, `speed` | Deterministic atmospheric particle layer (`confetti`, `snow`, `bokeh`, `sparks`, `rain`, `ripples`, or `embers`). |
| `split_screen` | `width`, `height`, `direction`, `gap`, `radius`, `border_color`, `border_width`, `label_size`, `panels` | Arranges 2–9 panels (`rect`, `image`, `svg`, `video_clip`, or `component`) in `horizontal`, `vertical` (with optional `ratio` weights) or `grid` layout with framed borders and optional corner `label` pills. |
| `pip` | `width`, `height`, `main`, `inset`, `corner`, `inset_scale`, `margin`, `radius`, `border_color`, `border_width`, `shadow`, `label_size` | Picture-in-Picture layout combining a full-frame `main` panel with a framed corner `inset` panel (`bottom_right`, `bottom_left`, `top_right`, `top_left`) and optional drop shadow. |
| `before_after` | `width`, `height`, `before`, `after`, `from_x`, `to_x`, `wipe_start_frame`, `wipe_end_frame`, `divider_color`, `divider_width`, `from_label`, `to_label` | Animated before/after comparison wipe sliding `after` and a vertical divider from `from_x` to `to_x` with optional corner labels. |
| `captions` | `source`, `width`, `height`, `max_words`, `pause_gap_sec`, `size`, `speaker_size`, `font`, `box_color`, `box_opacity`, `text_color`, `accent_color`, `radius`, `speaker_styles`, `hide_when_silent`, `screen_space` | Declarative non-overlapping lower-third captions expanded directly from an `rve align-words` JSON `source` for the scene's global frame window. Defaults to `hide_when_silent: true` (backdrop box shown only during active cues) and `screen_space: true` (pinned to viewport during `camera` / `camera_drift`). |
| `model_3d` | `source`, `width`, `height`, `pbr`, `material_style` (`sheen`, `bump_strength`, `bump_scale`, `toon_bands`, `outline`, `transmission`, `ior`), `atmosphere` (`fog_density`, `fog_start`, `fog_color_rgb`, `ground_reflection`, `ground_horizon`, `ssao_strength`, `ssao_radius`), `scene_lights`, `animation`, `environment`, `bloom`, `tonemap`, `shadow`, `shadow_resolution`, `shadow_bias`, `ground_shadow`, `cyclorama`, `lighting`, `dof` (`aperture`, `focus_distance`, `focus_object`, `post_process`), `samples`, `background`, `ambient`, `key_intensity`, `key_yaw_deg`, `key_elevation_deg`, `camera`, `camera_orbit`, `camera_path` | Imports a project-relative `.glb`/`.gltf` model into a native Scene35 `scene3d` / `scene3d_textured` layer with PBR materials (`pbr: true`), optional procedural `material_style` channels (`sheen`, `bump_strength`, `bump_scale`, `toon_bands`, depth-edge `outline`, Schlick Fresnel glass `transmission` and `ior`), optional `atmosphere` (exponential distance fog, screen-space wet ground/puddle reflections, and adjustable screen-space depth SSAO `ssao_strength`/`ssao_radius`), soft Vogel-disk/PCF key shadows (`shadow: true`), depth-buffer contact AO on HDR→AgX, radial-feathered `ground_shadow` disc, curved 3D `cyclorama` infinity-cove backdrop, `lighting: "three_point"` studio rig, thin-lens or single-pass `post_process` `dof`, `camera.projection` (`perspective`/`orthographic`), procedural studio HDRI (`environment`), unclamped HDR `bloom` before AgX filmic tone mapping (`tonemap`), `camera_orbit` turntables, and multi-waypoint `camera_path` choreography. |
| `device_3d` | `device`, `screen`, `body_color`, `screen_color`, `metallic`, `roughness`, `screen_emissive`, `lid_angle_deg`, `aspect`, plus all `model_3d` studio/camera/lighting/effect options | Pure-Rust procedural 3D product mockup (`phone`, `laptop`, or `card`) with beveled metallic frame, optional UV-mapped PNG `screen` texture with self-emission, and full studio HDRI, shadow, cyclorama, Bloom, AgX, DOF, and camera orbit/path support without external `.glb` files. |
| `extrude_3d` | `text`, `shape`, `font_path`, `depth`, `letter_spacing`, `color`, `emissive`, `metallic`, `roughness`, plus all `model_3d` studio/camera/lighting/effect options | Pure-Rust procedural 3D extruded typography (TrueType/OpenType glyph outlines triangulated with hole bridging) or 3D emblems (`star`, `hex`, `ring`, `rounded_box`) lowered directly into native Scene35 PBR with full studio lighting, shadows, Bloom, AgX, and camera choreography. |
| `stage_3d` | `objects` (`id`, `shape`: `box`\|`plane`\|`sphere`\|`cylinder`\|`cone`\|`torus`\|`capsule`\|`revolve`\|`bevel_box`\|`sweep`\|`loft`\|`heightfield`\|`stairs`\|`arch`\|`tree`, dimensions, `position`, `scale`, `csg: { op: "union"\|"subtract"\|"intersect", tool: { shape, ... } }`, relational `on: { target, face, offset }`, `pattern: { type: "linear"\|"radial", count, ... }`, named PBR `material` preset or explicit `color`, `metallic`, `roughness`, `emissive`, `sheen`, `toon_bands`, `outline`, `transmission`, `ior`), semantic `camera_focus: { target, shot, angle }`, plus all `model_3d` studio/camera/lighting/atmosphere/effect options | Declarative multi-object procedural 3D stage with exact bounding-box relational stacking (`on`), budgeted polyhedral BSP `csg` booleans, linear/radial arrays (`pattern`), 13 named PBR material presets (including Fresnel transmissive `clear_glass` and `frosted_glass`), and semantic target framing lowered directly into native Scene35 PBR. |
| `scene3d` | `scene3d`, `width`, `height` | Native Scene35 `scene3d` or `scene3d_textured` content object lowered from `model_3d`/`device_3d`/`extrude_3d`/`stage_3d` or authored directly. |

A curve is a `vector`, not a stack of rectangles:

```json motion-element
{"id":"smile","kind":"vector","x":470,"y":800,"color":"#050608",
 "shape":{"source":{"type":"inline","path":{"commands":[
   {"type":"move","to":[0,0]},
   {"type":"cubic","control1":[35,46],"control2":[105,46],"to":[140,0]}]}},
  "fill":false,"stroke":{"width":10}}}
```

## Rigs

A rig is a skeleton of bones with named poses; elements attached to a bone
move with it. The objects are the native scene ones, passed through unchanged
and checked by scene validation; [RIGS.md](RIGS.md) has the full model.

| Field | Meaning |
|---|---|
| `rig.bones` | `id`, optional `parent`, `rest` (`x`, `y` in pixels, `rotation_degrees`, `scale_x`, `scale_y`). A bone without a parent rests relative to the owner's top-left corner; a child rests relative to its parent bone. |
| `rig.poses` | `id`, `bones` (a list of `{"bone","delta"}`), and optional `ik_targets`: compile-time 2-bone analytical IK (`{"upper","lower","effector_offset":[x,y],"target":[x,y],"bend":"cw"|"ccw"}`) lowered to standard FK `rotation_degrees` deltas. |
| `rig.expressions` | `id` and `parts`: a list of `{"layer","delta"}` naming an element ID of the same owner; a delta has `x`, `y`, `scale_x`, `scale_y`, `rotation_degrees`, `opacity`. |
| `rig.playback` | `poses` and `expressions`: keys `{"frame","value","easing"}` with strictly increasing frames; `value` is a pose or expression `id`, `easing` a scene easing object such as `{"type":"step"}` (linear when omitted). |
| `rig_attachment` | `bone`, optional `mask_space` (`owner` or `bone`). The element's `x`/`y` becomes its offset from the bone origin, in the bone's rotated and scaled space. |
| `rig_playback` | The same shape as `rig.playback`, plus optional `lip_sync` (`source`, `speaker`, `idle`, `talk`, optional `blink`, `blink_interval_frames`, `blink_duration_frames`) and `auto_blink` (`idle`, `blink`, `interval_frames`, `duration_frames`) compiled from `rve align-words` JSON into step-eased expression keys. |

- The owner is the composition (`rig` at the top level; its elements are those
  of every scene, and playback frames count from the start of the video) or a
  component (`rig` inside the component; frames are component-local). An
  element attaches only to a bone of its own owner.
- A character is a component with a `rig`: each instance replays it, and
  `rig_playback` gives one instance its own performance. This is also the way
  to move, fade or apply `effects` to the character as a whole.
- Hide a mouth or eye variant through an expression `opacity` of 0, not
  through the element's own `opacity`.
- Not supported: runtime multi-chain IK, skinning and mesh deformation (compile-time 2-bone `ik_targets` on `rig.poses` lowers to FK). A `count`
  or `repeat` element compiles to several layers and should not be attached.
- Diagnostics warn (`component_clip_overflow`) if any attached rig element overflows its component's `width × height` bounds in `rest` or any named pose.

```json
{"format_version":1,"name":"arm","width":320,"height":240,
 "fps":{"numerator":30,"denominator":1},"background":"#101820",
 "theme":{"text":"#ffffff","accent":"#ffbf52","muted":"#63858f"},
 "font":{"path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"},
 "rig":{"bones":[{"id":"shoulder","rest":{"x":160,"y":60}},
                 {"id":"elbow","parent":"shoulder","rest":{"y":70}}],
        "poses":[{"id":"down","bones":[]},
                 {"id":"up","bones":[{"bone":"shoulder","delta":{"rotation_degrees":-90}},
                                     {"bone":"elbow","delta":{"rotation_degrees":-45}}]}],
        "playback":{"poses":[{"frame":0,"value":"down"},{"frame":30,"value":"up"}]}},
 "scenes":[{"id":"a","duration_frames":60,"elements":[
   {"id":"upper","kind":"rect","x":-8,"y":0,"width":16,"height":70,"radius":8,
    "color":"muted","rig_attachment":{"bone":"shoulder"}},
   {"id":"lower","kind":"rect","x":-7,"y":0,"width":14,"height":70,"radius":7,
    "color":"accent","rig_attachment":{"bone":"elbow"}}]}]}
```

A complete character with expressions and a second instance using
`rig_playback` is in `examples/motion-rig/motion.json`.

## Motion

- `enter`: `kind`, `delay_frames`, `duration_frames`, `distance`, `easing`.
  `exit`: the same without a delay; it always ends with the element's window.
- Kinds: `fade`, `slide_up`, `slide_down`, `slide_left`, `slide_right`,
  `scale_in`, `scale_out`, `pop`, `rotate_in`, `rotate_out`, `none`.
  `distance` is pixels for slides and degrees for rotations.
- `animate`: one two-point track, `property`, `from`, `to`, `start_frame`,
  `end_frame`, `easing`.
- `keyframes`: `property` (`x`, `y`, `opacity`, `scale_x`, `scale_y`, `scale` shorthand expanding to paired `scale_x`+`scale_y`, `rotation_degrees`) and `points` (`frame`, `value`, `easing`), plus
  `repeat` and `yoyo`. Repeats are unrolled; every key must stay inside the
  scene, so count the frames: `first + (repeat + 1) * span`.
- Properties: `x`, `y`, `opacity`, `scale_x`, `scale_y`, `rotation_degrees`.
  One authored track per property.
- Easing names: `linear`, `step`, `ease_in`, `ease_out`, `ease_in_out`, the CSS
  forms `ease`, `ease-in`, `ease-out`, `ease-in-out`, `cubic-bezier(a,b,c,d)`,
  `spring`, `spring(mass,stiffness,damping)`, `elastic_out`, `bounce_out`, and
  `sine|quad|cubic|quart|quint|expo|circ|back` with `_in`, `_out`, `_in_out`.
  A key of `theme.easings` or `theme.durations` may be used on `enter`/`exit`.

## Layout

A stack sets the `x`/`y` of its elements; text is measured with the project
font, so no size needs to be given.

| Field | Meaning |
|---|---|
| `direction` | `row` or `column`. |
| `x`, `y` | Origin of the stack in pixels: its left and top edge, not its centre. |
| `place` | `{"x","y"}`, each `start`, `center` or `end`: puts the stack's block at that position of the canvas on that axis, instead of `x`/`y`. |
| `gap`, `line_gap` | Space between items and between wrapped lines. |
| `align` | Cross axis: `start`, `center`, `end`, within the largest item. |
| `justify`, `length` | `"space_between"` needs a finite `length`. |
| `wrap` | Wrap inside `length`. |
| `padding` | One pixel value for all sides or separate `left`, `top`, `right` and `bottom` pixel insets. |
| `item_size` | Slot size for items without their own. |
| `elements` | Element IDs or nested stacks. |

`align: "center"` centres items on each other; `place` positions the whole
block. The block is the measured bounding box of the stack including its
`padding`, and the canvas is the owner's: the composition `width`/`height` for
a scene stack, the component's for a component stack. `center` makes the two
centres coincide, `start` and `end` make the left/top or right/bottom edges
coincide. An axis left out of `place` keeps the stack's `x` or `y`; giving
both `place.x` and a nonzero `x` (or `place.y` and `y`) is an error, as is
`place` on a nested stack.

```json
"elements":[{"id":"title","kind":"text","text":"Hello","size":96,"x":0,"y":0},
            {"id":"sub","kind":"text","text":"a longer second line","size":40,"x":0,"y":0}],
"stacks":[{"direction":"column","gap":24,"align":"center",
           "place":{"x":"center","y":"center"},"elements":["title","sub"]}]
```

## Transitions

`transition.kind`: `fade` (dip through the background), `slide_left`,
`slide_right`, `slide_up`, `slide_down`, `zoom`, `zoom_out`, `wipe_left`,
`wipe_right`, `wipe_up`, `wipe_down`, `iris`. A transition overlaps the two
scenes by its frames, which shortens the video by that amount: with audio
timed to absolute frames, use hard cuts or add the overlaps back.

## Text

- `reveal`: `kind` (`typewriter` or `fade`), `start_frame`, `stagger_frames`,
  `duration_frames`; per shaped cluster. `text_motion` is the native form.
- `count`: `from`, `to`, `start_frame`, `end_frame`, `decimals`, `prefix`,
  `suffix`; a number that counts up, built from one layer per value.
- Captions: scene `captions`, or ordinary text elements with windows.

## Audio

`audio_timeline` is the native scene audio object: `sample_rate`, `channels`,
`assets` (`id`, `path` relative to the output scene) and `tracks` (`id`,
`asset`, `start_frame`, `end_frame`, `gain`, optional `channel_map` — defaults to identity mono/stereo when omitted — and optional `fade_in_frames`/`fade_out_frames`). Tracks also accept
declarative compile-time FX helpers before native scene lowering:

- `fade_in_ms`, `fade_out_ms`: millisecond fade durations converted to exact integer
  `fade_in_samples` / `fade_out_samples` on the timeline sample rate.
- `filter`, `filter_seed`: pure-Rust voice filter (`none`, `radio`, or `telephone`).
- `duck_by`: sidechain ducking object (`{"track": "<id>"}` or `{"asset": "<id>"}`,
  plus optional `duck_db` default `-12.0`, `attack_ms` default `25.0`, `release_ms`
  default `220.0`) that automatically caches the processed mono WAV under
  `.rve-audio-fx/` and adapts `channel_map` cleanly.

`rve render` defaults to `--backend auto` (GPU when available, else CPU) and
`--video-codec auto` (host hardware H.264 + AAC when available, else built-in pure-Rust AV1).
Use `--video-codec av1 --single-file-pcm` for pure-Rust AV1 + PCM in MP4, `hevc-hw` for
hardware HEVC, `prores4444` / `webm-alpha` for transparent alpha overlays, or `gif` for
animated GIFs.

## Diagnostics

`rve motion inspect` and `rve motion compile` report structural lint warnings including
`empty_scene`, `stack_overflow`, `never_visible`, `entrance_fills_window`, `off_canvas`,
`low_text_contrast`, `component_clip_overflow`, `broken_nested_visibility` (empty
components, unreachable child windows, or `playback_start_frame` skipping past all
visible child elements), `caption_split_cut` (scene cut boundaries falling strictly
inside a spoken word from `kind: "captions"`), and `unused_override` (override IDs in
`overrides_file` or `--overrides` targeting nonexistent scenes or elements).

## Limits

The filter examples below use a 1080×1920 canvas.

| Limit | What happens | What to do |
|---|---|---|
| Effect work per frame | Blur and glow kernels cost `2*width*height*(2*ceil(3*sigma)+1)` units for positive sigma regardless of element size; a visible positive-sigma drop shadow adds five units per canvas pixel, against 4,000,000,000 per frame: at most 964 summed kernel taps for one exposure sample at 1080×1920 (a sigma-10 glow is 61 taps, sigma-30 is 181). Over the budget, compile and validate fail with "peak active filter work exceeds per-frame resource budget", naming the frame and the costliest layer. Exposure samples accumulate against the same budget. | Prefer small radii; put a shadow on the few elements that need it. |
| Per-cluster text reveal | An exposure has 268,435,456 units per output frame shared across text layers and shutter samples. Both CPU and GPU backends crop each visible cluster to its clipped box and charge twice that box plus its glyph boxes; audio-driven layers charge unclipped viewports. `rve validate SCENE --backend gpu` checks every frame before exporting. See [TEXT_MOTION](TEXT_MOTION.md). | Reduce cluster scale or text length, or fade whole lines. |
| `repeat`/`yoyo` keys | Compile fails when an unrolled key leaves the scene. | Count the frames (see Motion). |
| Preview sheet | 64 MiB for the sheet plus one frame: four 1080x1920 cells. | Split into several sheets. |
| Shader timeline with animated root rig, rig expressions or animated camera and reactive elements | The complete timeline must fit the default 1,000,000-frame reactive-analysis budget. Root signal tracks cover the complete timeline, must evaluate finitely outside their visible window, and count against the scene keyframe budget. | Shorten the timeline or make signal expressions finite throughout it. |
| Repeated keyframe track | 4096 slots. The compiler checks point count multiplied by play count before unrolling. | Shorten the track or reduce repetitions. |
| Motion document size | 8 MiB per `motion.json` input (1 MiB per `component_files` include, 8 MiB aggregate). | Split reusable characters into `component_files` or use `svg_path` assets. |

## Verify

Compile, validate, then look at frames: a preview sheet across every scene and
both sides of each cut. A feature that only has unit tests is not verified
until a rendered frame has been looked at.
