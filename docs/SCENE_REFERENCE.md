# Scene format reference

The one-page index of what a scene document (`scene.json`) can express at the
current schema version. It lists every field and tag once; the "Detail" column
names the document that explains the behaviour. A test
(`cargo test -p rve-scene --test reference_doc`) fails when a schema
property, variant tag or enumerated value is missing from this page.
`cargo test -p rve-scene --test schema_descriptions` checks that
every property in the current generated schema has a description.

Authoring a motion document instead? Use [MOTION_REFERENCE.md](MOTION_REFERENCE.md).
Writing Rust? Use [COMPOSE_REFERENCE.md](COMPOSE_REFERENCE.md).

## Inspect and verify

```sh
rve schema > scene.schema.json           # the current wire contract
rve explain layers.content               # one field: type, range, variants
rve validate project/scene.json          # schema plus semantic checks
rve preview-sheet project/scene.json --range 0..90 --count 4 --columns 4 --output sheet.png
```

Unknown fields and unknown versions fail; nothing is migrated implicitly
(`rve migrate` writes a new file). JSON Schema acceptance does not replace
`rve validate`: cross-field rules live there.

The current schema describes each property, including tagged variants, so
`rve explain PATH` reports the field's meaning alongside its type and limits.

## Coordinates, units and clocks

- Pixels. The canvas origin is its top-left corner, `+x` right, `+y` down.
- A layer's `transform.x` and `transform.y` translate its local coordinates
  in the owning canvas. Without an `anchor`, they locate the **local origin**.
  The origin depends on the content: top-left corner for `rect`, `text`,
  `svg`, `image`; centre for `circle`. See the Origin column below.
- Rotation and scale act about the local origin, or about `anchor` when set.
  An anchor at `[ax, ay]` remains at `[x + ax, y + ay]` after that transform.
  Positive `rotation_degrees` turns clockwise on screen.
- Colours are `[r,g,b,a]` sRGB floats in 0..1, straight alpha. `Palette`
  colours are the exception: 0..255 integer codes.
- Frames are integers. `end_frame` is exclusive. Frame `n` is at
  `n * denominator / numerator` seconds. Audio positions are samples.
- A mask is in the owner's canvas pixels, not in its layer's local space.
- Native 3D content is right-handed, Y up; a 3D camera looks along its local
  −Z. The 2D `camera` uses `+z` away from the viewer.
- IDs are 1–128 ASCII letters, digits, `.`, `_`, `-`, unique per category.
  Paths are project-relative with `/` separators.

Minimal scene:

```json
{"schema_version":35,"name":"minimal","width":320,"height":180,
 "fps":{"numerator":30,"denominator":1},"duration_frames":30,
 "background":[0,0,0,1],"fonts":[],
 "layers":[{"id":"dot","content":{"type":"circle","radius":40},
            "color":[1,0.4,0.1,1],"transform":{"x":160,"y":90}}]}
```

## Scene (root object)

| Field | Meaning | Detail |
|---|---|---|
| `schema_version` | `35`. Older values select frozen older contracts. | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `name` | Label. | |
| `width`, `height` | Canvas size in pixels, at least 1. | |
| `fps` | `{numerator, denominator}`, both positive (`FrameRate`). | |
| `duration_frames` | Length, at least 1. | |
| `background` | Canvas colour. | |
| `seed` | Scene seed mixed into procedural content. Default 0. | |
| `fonts` | Each `id`, `path`, `family`; at most 64. | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `font_scope` | Ordered font IDs used for fallback; absent means all `fonts`. | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `assets` | Each `id`, `path`, `kind`; `kind` is `svg`, `png`, `clip` (AV1 in MP4), `hdr` (3D environment) or `glb` (3D model). JPEG, WebP and embedded bytes are not supported; convert to PNG. | [IMAGE_ASSETS.md](IMAGE_ASSETS.md), [SVG.md](SVG.md) |
| `layers` | Painted in order; later layers are on top. See Layer. | |
| `compositions` | Reusable nested canvases. See Composition. | [COMPOSITIONS.md](COMPOSITIONS.md) |
| `camera` | 2D parallax camera for the root canvas. See Camera. | [CAMERAS.md](CAMERAS.md) |
| `rig` | Bones, poses and expressions for the root canvas. See Rig. | [RIGS.md](RIGS.md) |
| `audio` | Sound timeline. See Audio. | [AUDIO.md](AUDIO.md) |
| `output` | Dither, pixel canvas, motion blur. See Output. | |
| `authoring`, `authoring_instances` | Recipe ownership records; rendering ignores them. See Authoring records. | [STYLE_RECIPES.md](STYLE_RECIPES.md) |

## Layer

| Field | Meaning | Detail |
|---|---|---|
| `id` | Unique layer ID. | |
| `content` | What is drawn. See Content. | |
| `color` | Tint; multiplies asset colour (white keeps it). | |
| `transform` | `x`, `y` (translation in owner pixels before anchor adjustment), `scale_x`, `scale_y`, `rotation_degrees`, `opacity` (0..1), `anchor` (`[ax, ay]` pivot in local pixels; default is the local origin). | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `animations` | Tracks on transform properties. See Animation. | |
| `start_frame`, `end_frame` | Visibility window in owner frames; default is the whole duration. | |
| `gradient` | Paint gradient. See Gradients. | |
| `mask` | Alpha mask. See Mask. | |
| `effects` | Ordered effects, at most 8 per layer and 64 per scene. See Effects. | [EFFECTS.md](EFFECTS.md) |
| `backdrop` | Glass over the layers below: `sigma` (0..64), `tint`, optional `refraction` (the `displacement` fields). | [EFFECTS.md](EFFECTS.md) |
| `timeline` | Local clock remapping. See Timeline. | |
| `motion_path` | Path that is added to the animated `x`/`y`. See Motion path. | |
| `depth` | `z` (default 0), optional `screen_space` (default `false`; pins the layer to screen coordinates exempt from `camera` pan/zoom/roll and sorts it on top in declaration order under `order: "depth"`), and optional `keyframes`; requires an owner `camera`. | [CAMERAS.md](CAMERAS.md) |
| `text_motion`, `karaoke`, `text_layout` | Text-only extras. See Text. | [TEXT_MOTION.md](TEXT_MOTION.md) |
| `rig_attachment`, `rig_playback` | Bind the layer to a bone; replace a child composition's playback. See Rig. | [RIGS.md](RIGS.md) |
| `geometry` | `source_boil` / `mask_boil` held-drawing wobble for vector or brush content. See Line boil. | [LINE_BOIL.md](LINE_BOIL.md) |
| `sampling` | Raster filter for the `source` and the `mask`: `bilinear` or `nearest`. | [PIXELS_AND_OUTLINES.md](PIXELS_AND_OUTLINES.md) |
| `clip_clock` | Rational playback rate for `video_clip` content only. | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `audio_driver` | Drives one transform property from the audio envelope. See Audio. | [AUDIO_ENVELOPE_FOUNDATION.md](AUDIO_ENVELOPE_FOUNDATION.md) |

Compositing order: content → tint and gradient → effects → mask → opacity →
source-over.

## Content

`content.type` selects the variant. Sizes are local pixels unless stated.

| `type` | Fields | Origin of the layer position | Detail |
|---|---|---|---|
| `rect` | `width`, `height`, `radius` (corner, at most half the smaller side) | Top-left corner | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `circle` | `radius` | Centre | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `text` | `text`, `font` (font ID), `size`, `max_width` (wrap width) | Top-left of the layout box; with `text_layout`, the chosen baseline anchor | [TEXT_MOTION.md](TEXT_MOTION.md) |
| `svg` | `asset`, `width`, `height`; aspect-preserving fit. Animated SVG is not supported. | Top-left corner | [SVG.md](SVG.md) |
| `image` | `asset` (PNG), `width`, `height`; stretched to the box | Top-left corner | [IMAGE_BOX.md](IMAGE_BOX.md) |
| `image_region` | `asset`, `width`, `height`, `source_rect` (`[sx, sy, sw, sh]` in source PNG pixels) | Top-left corner | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `indexed_image` | `asset` (indexed PNG), `width`, `height`, `palette` (`embedded` with optional `cycle`, or `override` with a `palette`) | Top-left corner | [PIXELS_AND_OUTLINES.md](PIXELS_AND_OUTLINES.md) |
| `video_clip` | `asset` (kind `clip`), `width`, `height`, `source_fps`, `source_start_frame`, `source_frames`. Not allowed in masks. Embedded clip audio is rejected; put sound in `audio`. | Top-left corner | [CLIP_DECODE.md](CLIP_DECODE.md) |
| `vector` | `shape`. See Vector. | Path coordinates are local units from the local origin | [VECTOR.md](VECTOR.md) |
| `brush_stroke` | `stroke`. See Brush stroke. | Same as `vector` | [BRUSHES.md](BRUSHES.md) |
| `particles` | `emitter`, `radius` (of each particle). See Particles. | `origin` is in layer-local pixels | [crates/render/README.md](../crates/render/README.md) |
| `liquid_field` | `field`: `blobs` (1–32, each `center`, `radius`, `animations`), `smoothness`, `soft_edge` | `center` is in layer-local pixels | [EFFECTS.md](EFFECTS.md) |
| `glyph_field` | `field`: `glyph`, `blobs`, `operation` (`union`, `intersection`), `smoothness`, `soft_edge`. See Text. | Glyph layout starts at the layer-local origin; blob centers use layer-local pixels | [GLYPH_FIELDS.md](GLYPH_FIELDS.md) |
| `composition` | `composition` (definition ID). Not allowed as a mask. | Top-left of the child canvas | [COMPOSITIONS.md](COMPOSITIONS.md) |
| `scene3d` | `scene`. See Native 3D. | Viewport top-left | [NATIVE3D_FOUNDATION.md](NATIVE3D_FOUNDATION.md) |
| `scene3d_textured` | `scene`, `textures`. See Native 3D. | Viewport top-left | 3D_V2_PLAN.md |
| `scene3d_asset` | `asset` (kind `glb`), `width`, `height` (1..4096), `clear_rgba`, `animation` (index in the model), `pbr`, `scene_lights` | Viewport top-left | [GLTF_IMPORT_STATUS.md](GLTF_IMPORT_STATUS.md) |

## Animation

| Field | Meaning | Detail |
|---|---|---|
| `animations[].property` | `x`, `y`, `scale_x`, `scale_y`, `rotation_degrees` or `opacity`. One track per property. | [SCENE_FORMAT.md](SCENE_FORMAT.md) |
| `animations[].keyframes` | `[{frame, value, easing}]`, strictly increasing `frame`. The value holds before the first and after the last key. | |
| `easing` | Belongs to the segment leaving its key. `type` is `linear` (default), `step`, `cubic_bezier` (`x1`, `y1`, `x2`, `y2`; x in 0..1), `spring` (`mass`, `stiffness`, `damping`, `initial_velocity`), `elastic` or `bounce`. | |

Colour, size and text are not animatable by track; use `opacity` crossfades
between layers, `scale_x`/`scale_y`, or a `vector` `morph`.

### Timeline

`timeline` holds `stages`, evaluated outermost first, at most 16.

| Field | Meaning |
|---|---|
| `mapping` | `start_frame`, `delay_frames`, `stagger_frames`, `duration_frames`, `iterations` (null repeats forever), `direction` (`normal`, `reverse`, `alternate`, `alternate_reverse`). |
| `stagger_index` | Multiplies `stagger_frames` for this layer. |

Detail: [crates/animation/README.md](../crates/animation/README.md).

### Motion path

| Field | Meaning |
|---|---|
| `path` | `segments` (connected `line` with `start`, `end`, or `cubic_bezier` with `start`, `control1`, `control2`, `end`) and an optional `transform` holding `matrix` `[a,b,c,d,tx,ty]`. Points are offsets added to the layer's `x`/`y`. |
| `start_frame`, `end_frame`, `easing` | Travel window; the position holds outside it. |
| `orient_to_path` | Adds the tangent angle to the rotation. |

## Gradients

Coordinates are layer-local pixels from the local origin. 2–16 `stops`, each
`offset` (0..1, increasing) and `color`.

| `type` | Fields |
|---|---|
| `linear` | `start`, `end`, `stops`; interpolates in linear-premultiplied colour. |
| `linear_srgb` | Same fields; interpolates in encoded sRGB. |
| `radial` | `center`, `radius`, `stops`. |

Conic gradients are not supported; build one from `vector` wedges.

## Mask

| Field | Meaning |
|---|---|
| `content` | Any content except `composition` and `video_clip`. Shapes mask by coverage, assets by alpha. |
| `transform`, `animations` | Placement in **owner canvas pixels**, independent of the layer transform (or in bone space with `mask_space`). |
| `invert` | Use `1 − alpha`. |

One mask per layer; a mask has no mask, effects or gradient of its own. For
several masks, nest the layer in a composition and mask the instance.

## Effects

`effects[].type` selects the variant; order matters. Lengths are output pixels.
Detail and formulas: [EFFECTS.md](EFFECTS.md), [PIXELS_AND_OUTLINES.md](PIXELS_AND_OUTLINES.md).

| `type` | Fields |
|---|---|
| `blur` | `sigma` (0..64). |
| `glow` | `sigma`, `color`, `intensity` (0..16). |
| `drop_shadow` | `offset` (`[dx, dy]`, positive shifts right/down), `sigma`, `color`. |
| `bloom` | `threshold`, `knee` (0..1), `sigma`, `intensity`. |
| `grain` | `amount` (0..1), `chromatic`, `seed`, `hold_frames`, `clock`. |
| `displacement` | `amplitude_px` (`[x, y]`), `cell_size_px`, `edge` (`transparent`, `clamp`), `seed`, `hold_frames`, `clock`. |
| `kernel` | `kernel` (installed ID; `posterize-linear-v1` is built in), `parameters` (up to 16), `seed`, `hold_frames`, `clock`. Inline shader code is not supported. |
| `pixel_grid` | `cell_px` (cell width and height in output pixels, `[w, h]`), `origin_px` (top-left cell corner in owner-canvas pixels; offsets repeat modulo cell size), `edge`. |
| `palette_quantize` | `palette` (`colors`, optional `cycle`), `alpha` (`preserve`, or `binary` with `threshold`). |
| `alpha_outline` | `color`, `radius_px` (outline radius in output pixels, 0..32), `threshold`, `placement` (`outside`, `inside`, `both`). |

`clock` is `owner` (composition frame) or `layer` (layer-local frame).
`cycle` rotates palette entries: `start`, `length`, `rate_hz` (rational entry shifts per second), `direction`
(`forward`, `reverse`), `phase_offset`, `clock`.

## Vector

`shape` fields. Detail: [VECTOR.md](VECTOR.md), [EDITABLE_VECTORS.md](EDITABLE_VECTORS.md).

| Field | Meaning |
|---|---|
| `source` | `inline` with `path` (`commands`, `fill_rule`: `non_zero` or `even_odd`), or `svg_path` with `asset` and `path_id`. |
| `commands` | `move` (`to`), `line` (`to`), `cubic` (`control1`, `control2`, `to`), `close`. Quadratics and arcs are not accepted inline; convert to cubics (SVG import does). |
| `fill` | Fill the path. Default true. |
| `stroke` | `width`, `line_cap` (`butt`, `round`, `square`), `line_join` (`miter`, `round`, `bevel`), `miter_limit`, `dash_array`, `dash_offset`. |
| `miter_limit` | Maximum ratio of miter length to stroke width before a join is beveled. |
| `reveal` | `keyframes` of `frame`, `range` (`start`, `end` as arc fractions), `easing`: draws part of the path. |
| `morph` | `target` (a source with matching topology) and `keyframes` of `frame`, `progress` (0..1), `easing`. |

### Brush stroke

`stroke` fields. Detail: [BRUSHES.md](BRUSHES.md).

| Field | Meaning |
|---|---|
| `source`, `reveal`, `morph` | As in Vector. |
| `width`, `spacing` | Dab size and distance along the path, local units. |
| `tip` | `aspect` (0.25..4), `angle_deg`, `hardness` (0..1). |
| `opacity`, `pigment_variation`, `jitter` | 0..1 each. |
| `grain` | `amount` (0..1), `cell_size`. |
| `seed` | Stroke seed. |

### Line boil

`geometry.source_boil` and `geometry.mask_boil`. Detail: [LINE_BOIL.md](LINE_BOIL.md).

| Field | Meaning |
|---|---|
| `path_id`, `point_ids` | Which path and which points wobble. |
| `amplitude` | Maximum `[x, y]` offset in path-local units. |
| `drawing_rate_hz` | Rational drawings per second. |
| `seed` | Wobble seed. |

### Particles

`emitter` fields; velocities are units per frame, acceleration units per
frame². Detail: [crates/render/README.md](../crates/render/README.md).

| Field | Meaning |
|---|---|
| `origin`, `position_spread` | Birth point and symmetric random offset per axis, in layer-local pixels. |
| `velocity_min`, `velocity_max` | Inclusive per-axis bounds used to sample birth velocity, in pixels per frame. |
| `acceleration` | Constant `[x, y]` acceleration in pixels per frame squared. |
| `start_frame`, `interval_frames` | First emission frame and frame interval between emissions. |
| `burst_count` | Number of particles emitted in each burst. |
| `emissions` | Total burst count; null emits indefinitely. |
| `lifetime_frames`, `seed` | Lifetime and seed. |

## Text

Detail: [TEXT_MOTION.md](TEXT_MOTION.md), [KARAOKE_CUES.md](KARAOKE_CUES.md), [GLYPH_FIELDS.md](GLYPH_FIELDS.md).

| Field | Meaning |
|---|---|
| `text_layout` | Single line anchored at the layer position: `alignment` (`left`, `center`, `right`, `start`, `end`), `baseline` (`top`, `hanging`, `middle`, `alphabetic`, `ideographic`, `bottom`), `direction` (`ltr`, `rtl`), `max_width` (condenses, does not wrap). Not combinable with `gradient`, `text_motion` or `karaoke`. |
| `ltr`, `rtl` | Set left-to-right or right-to-left base text direction. |
| `ideographic` | Places text using its ideographic baseline metric. |
| `text_motion` | Per-cluster animation: `unit` (`shaped_cluster`), `tracks` (at most 6), `stagger_frames`, `start_frame`, `order` (`logical`, `visual_left_to_right`, `visual_right_to_left`), `anchor` (`baseline_center`, `ink_center`). Per-character splitting inside a cluster is not supported. |
| `karaoke` | Word highlighting from `audio.word_cues`: `bindings` (`byte_start`, `byte_end`, `cue_index`), `clock` (`root_audio_word_cues`), `mode` (`step`, `cluster_sweep`), `before_color`, `active_color`, `after_color`. Timing is authored; there is no speech recognition. |
| `glyph` | Glyph-field source: `text`, `font`, `size`, `max_width`, `alpha_threshold` (1..255), `texel_size` (0.5..4), `distance_range` (2..128). |

Centred text: `text_layout` with `alignment` `center` puts the line's centre at
the layer `x`.

## Composition

A definition in `compositions`; drawn by `composition` content.
Detail: [COMPOSITIONS.md](COMPOSITIONS.md).

| Field | Meaning |
|---|---|
| `id`, `width`, `height`, `duration_frames`, `background`, `seed` | The child canvas and its own clock. |
| `layers`, `camera`, `rig`, `font_scope` | As at the root, local to the child. |
| `pixel_canvas` | Strict palette canvas: `cell_px`, `palette`, `alpha_threshold`. |

A composition has no `audio`, `fonts`, `assets` or `output` of its own; those
stay at the root.

## Camera

2D billboard camera on the root or a composition. Detail: [CAMERAS.md](CAMERAS.md).

| Field | Meaning |
|---|---|
| `position` | `[x, y, z]`. `[width/2, height/2, −focal]` with unit `zoom` is the identity view of depth 0. |
| `projection` | `perspective` with `focal_length_px`, or `orthographic` with `pixels_per_unit`. |
| `near`, `far` | Positive clip distances, `near < far`. |
| `zoom`, `roll_degrees` | Positive roll turns the picture counter-clockwise. |
| `order` | `layer_order` (paint order) or `depth` (far to near). |
| `animations` | Tracks with `property` `x`, `y`, `z`, `zoom` or `roll_degrees`. |

Pitch, yaw and tilted planes are not supported here; use Native 3D.

## Rig

Detail: [RIGS.md](RIGS.md), [RIG_CUES.md](RIG_CUES.md).

| Field | Meaning |
|---|---|
| `bones` | `id`, `parent`, `rest` (`x`, `y`, `scale_x`, `scale_y`, `rotation_degrees` relative to the parent bone). |
| `poses` | Named: `id`, `bones` (each `bone`, `delta`). |
| `expressions` | Named: `id`, `parts` (each `layer`, `delta` transform). |
| `playback` | `poses` and `expressions` keyframes: `frame`, `value` (a pose or expression ID), `easing`. |
| `rig_attachment` | On a layer: `bone`, `mask_space` (`owner` or `bone`). |
| `rig_playback` | On a composition layer: replaces the child's `playback`. |

Forward kinematics only; IK, skinning of 2D art and physics are not supported.

## Native 3D

For `--backend cinema`, the optional Scene35 `pbr` controls below are omitted when disabled. Raster backends ignore them.

- `clearcoat` is dielectric coating coverage in [0,1]. The coating has a fixed smooth GGX lobe.
- `absorption_rgb` is a linear RGB triple of Beer–Lambert extinction coefficients, each 0–10000 per world unit. Use closed outward-facing geometry, `transmission` above zero and dielectric `ior`. Nest closed solids in boundary order. The camera starts in air. Directional lights sample reflective and refractive caustics from shadow-casting dielectric boundaries onto visible diffuse surfaces. Use separate, nonoverlapping glass solids for the photon pass. See [Cinema limits](COMPOSE.md#cinema-transport).
- `diffusion_rgb` is an RGB triple of diffuse scattering radii, each 0–10000 world units. The depth and normal guided screen-space approximation caps projected sigma at eight pixels. It does not simulate tissue layers.
- `skin` enables a two-layer random walk inside a closed outward-oriented solid. Set `metallic`, `transmission` and `diffusion_rgb` to zero. The boundary uses `ior`. Set all six fields of `SkinVolume3d`. The values below are artistic parameters tied to object scale.
  - `epidermis_depth` measures the outer shell inward from the nearest surface in world units, 0–10000.
  - `epidermis_absorption`, `epidermis_scattering`, `dermis_absorption`, `dermis_scattering` are linear RGB triples of nonnegative coefficients per world unit, each at most 10000.
  - `anisotropy` is the Henyey–Greenstein phase parameter, −0.99 to 0.99. Zero gives isotropic scattering. Positive values favour forward motion.

`scene` fields. World space is right-handed, Y up, units are arbitrary.
Rotations are quaternions `[x, y, z, w]`. Detail:
[NATIVE3D_FOUNDATION.md](NATIVE3D_FOUNDATION.md), 3D_V2_PLAN.md,
[NATIVE_CAMERA_ORBIT.md](NATIVE_CAMERA_ORBIT.md), [SKINNING_3D.md](SKINNING_3D.md).

| Field | Meaning |
|---|---|
| `width`, `height`, `clear_rgba`, `samples` | Viewport (1..4096), clear colour, `center` or `fixed4` anti-aliasing. |
| `ambient_rgb`, `environment_asset` | Ambient light; optional `hdr` asset for image-based light. |
| `camera` | Rust `scene3d_eval::sample_camera3d` samples a validated camera at a frame or subframe with the same pose interpolation as full scene evaluation. `pose` (`translation`, `rotation_xyzw`), `projection` (`perspective` with `vertical_fov_degrees`, or `orthographic` with `vertical_span`), `near`, `far`, `animations` (`translation` axis tracks, `rotation` keys), `depth_of_field` (`aperture_radius`, `focus_distance`, optional `post_process` bool for single-pass depth-buffer bokeh DOF), `focus_object`, optional `atmosphere` (`fog_density` 0..2, `fog_start`, `fog_color_rgb`, `ground_reflection` 0..1, `ground_horizon` 0.2..0.95, `ssao_strength` 0..1, `ssao_radius` 1..24). Looks along local −Z. |
| `meshes` | `id`, `source`: `box` (`size`), `plane` (`size`), `uv_sphere` (`radius`, `latitudes`, `longitudes`), `cylinder` (`radius_top`, `radius_bottom`, `height`, `radial_segments`), `torus` (`major_radius`, `minor_radius`, `major_segments`, `minor_segments`), `capsule` (`radius`, `cylinder_height`, `radial_segments`, `rings`), `revolve` (`profile`, `radial_segments`), `bevel_box` (`size`, `bevel`, `segments`), `sweep` (`path`, `radius`, `radial_segments`), `loft` (`rings`), `heightfield` (`size`, `subdivisions`, `amplitude`, `frequency`, `seed`), `indexed` (`vertices`, `triangles`), `skinned_indexed` (adds `skin`). |
| `vertices` | Each `position`, `normal`, `color`. |
| `skin` | `joints` (each `parent`, `transform`, `inverse_bind`, `animations`) and `influences` (each `joints`, `weights`, four per vertex). |
| `materials` | `id`, `base_rgba`, `diffuse`, `specular_rgb`, `shininess`, `alpha` (`opaque`, `mask` with `cutoff`, `blend`), `cull` (`back`, `none`), `pbr` (`metallic`, `roughness`, `emissive_rgb`, `normal_scale`, optional style channels `sheen` 0..1, `bump_strength` 0..1, `bump_scale` 0.1..256, `toon_bands` 0 or 2..16, `outline` 0..1 depth-edge silhouette ink, `transmission` 0..1 Fresnel glass, `ior` 1.0..2.5). |
| `objects` | `id`, `mesh`, `material`, `transform` (`translation`, `rotation_xyzw`, `scale`), `animations` (`translation`, `rotation`, `scale`), `casts_shadow`, `receives_shadow`. |
| `lights` | `id`, `linear_rgb`, `intensity`, `intensity_keys`, `rotation_xyzw`, `rotation_keys`, `shadow`, `emitter` (`point` or `spot` with `position`, `range`, `inner_cone_radians`, `outer_cone_radians`), `position_tracks`. At most 8. Without `emitter` the light is directional. |
| `shadow` | `none`, or `orthographic` with `origin`, `origin_translation_tracks`, `vertical_span`, `near`, `far`, `resolution`, `bias_ndc`, `filter` (`one`, `pcf3x3`). |
| Axis track | `axis` (`x`, `y`, `z`) and `keyframes`. |
| Rotation key | `frame`, `value_xyzw`, `easing`. |
| `textures` | `mesh_uvs` (`mesh`, `uv`, `tangents`), `materials`, `emissive`, `metallic_roughness`, `normal_maps` (each binding `material`, `asset`). Base textures must be opaque PNG. |

### Native 3D field details

| Field | Meaning |
|---|---|
| `ambient_rgb` | Ambient illumination as linear RGB intensities. |
| `clear_rgba` | Encoded-sRGB straight-alpha colour used to clear the 3D viewport. |
| `scene_lights` | Opts a referenced model into its authored punctual lights. |
| `uv_sphere` | Generates a sphere mesh from a radius and latitude/longitude subdivisions. |
| `cylinder` | Generates a cylinder, frustum, or cone (`radius_top`, `radius_bottom`, `height`, `radial_segments`). |
| `torus` | Generates a torus in local XZ (`major_radius`, `minor_radius`, `major_segments`, `minor_segments`). |
| `capsule` | Generates a vertical capsule (`radius`, `cylinder_height`, `radial_segments`, `rings` per hemisphere). |
| `revolve` | Sweeps a 2D `[radius, y]` `profile` around local Y (`radial_segments`). |
| `bevel_box` | Generates a rounded/beveled box (`size`, `bevel` radius, `segments` per corner). |
| `sweep` | Sweeps a circular tube of `radius` along a 3D `path` with end caps (`radial_segments`). |
| `loft` | Connects two or more closed 3D cross-section `rings` into a smooth lofted surface. |
| `heightfield` | Generates a deterministic 2D fBm terrain/wave mesh (`size`, `subdivisions`, `amplitude`, `frequency`, `seed`). |
| `latitudes`, `longitudes` | Number of vertical and around-axis subdivisions of a UV sphere. |
| `vertical_fov_degrees` | Perspective camera vertical field of view in degrees. |
| `vertical_span` | Height of an orthographic view in 3D world units. |
| `origin_translation_tracks` | Axis tracks that animate a shadow camera's world-space origin. |
| `bias_ndc` | Shadow depth comparison offset in normalized device coordinates. |
| `pcf3x3` | A 3×3 percentage-closer shadow filter. |
| `value_xyzw` | Quaternion components x, y, z, w at a rotation key. |

## Audio

Detail: [AUDIO.md](AUDIO.md), [AUDIO_EDIT.md](AUDIO_EDIT.md).

| Field | Meaning |
|---|---|
| `sample_rate`, `channels` | Output format; mono or stereo. |
| `assets` | Each `id`, `path`: WAV files, separate from the visual `assets`. Compressed audio is not supported here; convert to WAV. |
| `tracks` | `id`, `asset`, `start_frame`, `end_frame`, `source_start_sample`, `source_end_sample`, `gain`, `fade_in_samples`, `fade_out_samples`, `loop`, `channel_map` (output × source matrix), `playback_rate` (rational; changes pitch), `transition`. |
| `transition` | `fade_in` / `fade_out`, each `start`, `end` in absolute output samples. |
| `word_cues` | `text`, `start_sample`, `end_sample`; used by `karaoke`. |
| `audio_driver` | On a layer: `property`, `measure` (`rms`, `peak`), `window_samples`, `gain`, `bias`, `min`, `max`. |

## Output

| Field | Meaning | Detail |
|---|---|---|
| `dither` | `ordered_bayer8`. | [EFFECTS.md](EFFECTS.md) |
| `pixel_canvas` | Strict palette output; fields as in Composition. | [PIXELS_AND_OUTLINES.md](PIXELS_AND_OUTLINES.md) |
| `temporal` | `motion_blur`: `samples` (2..16), `shutter` (`numerator`/`denominator` of a frame), `boundary` (`clamp`). | [TEMPORAL.md](TEMPORAL.md) |

Codec, container and bitrate are not scene fields; they are `rve render`
options ([RENDER_MODES.md](RENDER_MODES.md)).

## Authoring records

Written by recipe tools, never by hand. Detail: [STYLE_RECIPES.md](STYLE_RECIPES.md).

| Field | Meaning |
|---|---|
| `authoring` | `recipe_id`, `recipe_revision`, `instance_id`, `compiler_version` (`rve-recipe-1`), `compiler_source_hash`, `compiler_generated_digest`, `managed_scene_digest`, `storage_hash`, `bindings` (`member_id`, `role`). |
| `authoring_instances` | The same plus `owner_layer_id`, `root_composition_id`, `composition_ids`, `subtree_digest`, `version`. |

### Authoring record fields

| Field | Meaning |
|---|---|
| `recipe_id`, `recipe_revision` | Identity and revision of the source recipe. |
| `compiler_version` | Version identifier of the recipe compiler. |
| `compiler_source_hash` | Digest of the compiler input captured in the record. |
| `compiler_generated_digest` | Digest of the compiler's generated scene content. |
| `member_id` | Identifier of the scene member associated with a binding role. |
| `owner_layer_id` | Layer that owns a managed instance. |
| `root_composition_id` | Root composition belonging to that instance. |
| `composition_ids` | Composition IDs belonging to the managed instance. |
| `subtree_digest` | Digest of the instance's managed subtree. |

## Limits

Defaults; the full table is in [SCENE_FORMAT.md](SCENE_FORMAT.md), "Resource
limits and filter work".

- 4,096 layers, 64 fonts, 256 assets, 1,000,000 keyframes, coordinates within ±1e9.
- 8 effects per layer, 64 per scene; blur work per frame is budgeted.
- New video outputs are capped at 300 seconds by project policy (AGENTS.md).

- Dynamic text paint has an exposure-wide limit of 268,435,456 work units. Both
  CPU and GPU backends crop each visible cluster pass and charge clipped cluster
  and glyph areas; audio-driven layers charge unclipped viewports. Run
  `rve validate SCENE --backend gpu` to check before exporting.
