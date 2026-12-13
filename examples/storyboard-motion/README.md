# Storyboard pan and zoom

Storyboard layout version 2 adds aspect-preserving full-canvas cover and
owner-local pan/zoom poses to the existing faded-shot workflow. Each shot
declares its actual source pixel dimensions and two to sixteen poses. A pose
contains a local `frame`, `zoom` in 1–8 and horizontal/vertical alignment in
0–1. Zero alignment selects the left/top crop edge; one selects right/bottom.
Source width/height are bounded to 1–16384 with aspect ratio 1/64–64.

The base image size is `max(canvas_width, canvas_height * source_aspect)` by
`max(canvas_height, canvas_width / source_aspect)`. Endpoint rectangles cover
the canvas. Uniform scale and translation interpolate linearly between them;
the cover inequalities are convex, so the complete interpolated rectangle
continues covering the canvas to floating-point precision. Actual transparent
source pixels remain transparent. The supplied source dimensions must match
the asset: preparation does not inspect or authenticate image metadata.

Pose clocks start at zero inside each shot group. Fade/window events keep the
existing storyboard owner clock. A pose need not coincide with a fade event;
after the final pose, the image holds until the shot ends. Caption and matte
remain stationary while the image moves. Overlapping shots retain ordinary
group-opacity source-over behavior. The version-1 API and source remain
unchanged; `styles storyboard` selects preparation by the explicit version.

### Coordinated easing (version 3)

The version-3 wrapper adds one easing choice per shot without changing the
version-2 layout or its default linear interpolation. Its `motion` field holds
the complete version-2 layout; `easing` holds one `linear` or `ease_in_out`
string per shot in the same order. For a single shot, the wrapper is
`{"version":3,"motion":<version-2 layout>,"easing":["ease_in_out"]}`
(replace the placeholder with an actual JSON object).

The eased curve is cubic Bézier `(0.42, 0, 0.58, 1)`. All four translation and
scale channels share its bounded progress, so their convex cover constraints
remain intact throughout each segment. Set the compile request's recipe revision
to `3`. Fade and caption timing remain independent. Easing changes motion timing,
not source validation, optical cropping, encoded quality or human acceptance.

### Linked cross-dissolves (version 4)

Version 4 wraps a version-3 object as `{"version":4,"eased":<version-3 layout>}`
and requires at least two shots. For every consecutive pair, set the outgoing
shot's `exit_start_event` to the incoming shot's `start_event`, and the outgoing
`end_event` to the incoming `enter_end_event`. The compile request supplies each
shared event once and uses recipe revision `4`. The ordinary compiler still
requires each shot's four event times to be strictly increasing.

The outgoing group stays at full opacity below the fading-in incoming group and
is removed when its end event occurs. With opaque full-canvas shots this gives
a source-over dissolve without exposing the background at the overlap midpoint;
the last shot retains its ordinary fade-out. Transparent sources and translucent
mattes can expose underlying content and are not a guarantee of opaque output.
Caption groups also overlap during the transition. This is a bounded transition
primitive, not an automatic story editor or a claim of visual approval.

### Directional slide-over transitions (version 5)

Version 5 uses `{"version":5,"eased":<version-3 layout>,"direction":"left"}`.
Directions are `left`, `right`, `up` and `down`; the value describes the incoming
shot's motion. Use the linked event names required by version 4 and recipe
revision `5` in the compile request. The outgoing shot remains stationary while
the incoming opaque group slides over it at a linear rate. The first shot retains
its fade-in and the last its fade-out; internal image pan/zoom retains version-3
easing. This is slide-over, not a push of both shots.

Opaque full-canvas outgoing content covers the root behind the incoming edge.
Translucent sources or mattes may reveal underlying content. Captions travel with
their incoming group. The CPU/CLI and encoded study
checks selected original scenes; arbitrary transitions and human visual quality
remain outside its scope.

Generate an original 16×8 opaque color-grid source, copied OFL font/license,
layout and request in a new SSD directory, then exercise the real CLI:

```sh
cargo run --locked --offline -j 2 -p rve-project --example create_storyboard_motion_project -- ./artifacts/storyboard-motion-demo
./rve styles storyboard artifacts/storyboard-motion-demo/layout.json --output artifacts/storyboard-motion-demo/definition.json
./rve styles compile artifacts/storyboard-motion-demo/definition.json artifacts/storyboard-motion-demo/request.json --output artifacts/storyboard-motion-demo/scene.json
./rve preview artifacts/storyboard-motion-demo/scene.json --backend cpu --frame 14 --no-cache --output artifacts/storyboard-motion-demo/start.png
./rve preview artifacts/storyboard-motion-demo/scene.json --backend cpu --frame 30 --no-cache --output artifacts/storyboard-motion-demo/moved.png
```

Changing only the request canvas aspect recomputes cover geometry. The helper
does not provide rotation, arbitrary overshooting easing, focal-object tracking,
sub-rectangle clipping, caption fitting, encoded
quality, general GPU parity or independent human visual acceptance.

### Eased slide-over transitions (version 6)

Version 6 wraps the unchanged version-5 layout and selects one curve for every
incoming slide: `{"version":6,"slide":<version-5 layout>,"transition_easing":"ease_in_out"}`.
The other accepted value is `linear`. Compile with recipe revision `6`.
The ease-in-out curve uses cubic Bézier control points `(0.42,0)` and
`(0.58,1)`; it stays within the transition interval and does not overshoot.
The outgoing shot stays stationary and inner pan/zoom keeps its own version-3
curve. Version 5 and its linear behavior are unchanged. As with version 5,
transparent sources or mattes can reveal underlying content.

## Captured PNG source dimensions

Versions 2–6 can derive each shot's cover aspect from an existing scene's captured
PNG assets instead of trusting `source_size` hints:

```sh
rve styles storyboard examples/storyboard-motion/layout.json \
  --assets-from ./artifacts/my-story/scene.json \
  --output ./artifacts/my-story/resolved-definition.json
```

The source scene must declare the shot asset IDs. The helper fully validates and
decodes each distinct PNG using the existing PNG limits, reads only the captured
immutable bytes, releases decoded pixels per asset, and reports dimensions and
BLAKE3 identities in the JSON result. Missing, malformed, unsupported SVG or
out-of-budget sources reject the whole preparation without publishing a recipe.
Version 1 and all layouts without `--assets-from` retain their existing behavior.
The Rust APIs are `prepare_storyboard_motion_from_project`,
`prepare_storyboard_eased_motion_from_project`,
`prepare_storyboard_crossfade_motion_from_project` and
`prepare_storyboard_slide_motion_from_project` and
`prepare_storyboard_eased_slide_motion_from_project`. They share one source resolver;
the returned `layout` is the resolved inner version-2 motion layout, while the
returned definition retains its requested easing, dissolve or slide direction.

The resulting recipe fixes the measured source aspects. A later request must use
assets with those same aspects; the recipe does not automatically re-inspect a
new request or perform subject-aware cropping. The helper does not inspect EXIF,
apply ICC orientation, certify text readability or prove general visual quality.
