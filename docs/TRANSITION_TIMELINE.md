# Scene transition export

Versions 3 and 4 accept an ordered multi-scene timeline with up to 64 clips:

```json
{
  "version": 3,
  "scenes": [
    {"scene": "first.json", "start_frame": 0, "duration_frames": 90},
    {"scene": "second.json", "start_frame": 0, "duration_frames": 90,
     "transition": {"frames": 15, "shader": "chromatic-split", "ease": "power2.inOut"}},
    {"scene": "third.json", "start_frame": 0, "duration_frames": 90}
  ]
}
```

An omitted incoming `transition` is a hard cut; a specified transition must
have positive `frames`. For a present transition with omitted `shader`, version 3
defaults to `flash-through-white` for compatibility; version 4 defaults to
`crossfade` as in HyperFrames. Ease defaults to `power2.inOut` in both. Each
transition overlaps the preceding clip. Three clips may not
overlap on the same frame, and the first clip may not have a transition. Each
clip's `start_frame` is a source trim, not a global placement. An export reports
each transition or cut in its `transitions` array. Versions 1 and 2 remain valid.
For motion documents with an animated root rig, a rig with expression parts, or an animated root camera,
`motion compile-timeline` sets each clip's source trim to that scene's
global start. The generated scene retains the global rig and camera clock.

Versions 3 and 4 also accept an optional `"audio_scene": "music.json"` alongside
`scenes`. That project must contain audio and have the exact timeline duration
and frame rate. Its audio plays once on the global clock, without visual
transition fades; its sample rate and channel count must match any clip audio.
It is included in input limits and output protection. `motion compile-timeline`
generates this file when the recipe contains an `audio_timeline`.

`motion compile-timeline` also records an `analysis_source` when it bakes
audio-reactive motion. The source is a safe project-relative file, must remain
present, and cannot be overwritten by timeline export. Its data is analyzed
while compiling rather than mixed into the output automatically.

Versions 1 and 2 use two separately rendered scene projects. For
example, with `first.json` and `second.json` alongside the timeline:

```json
{
  "version": 2,
  "from": {"scene": "first.json", "start_frame": 0, "duration_frames": 90},
  "to": {"scene": "second.json", "start_frame": 0, "duration_frames": 90},
  "transition_frames": 15,
  "shader": "chromatic-split"
}
```

```sh
rve transition-timeline-preview timeline.json --frame 45 --output preview.png --backend cpu
rve transition-render timeline.json --output result.mp4 --backend cpu \
  --quantizer 0
```

Preview renders the requested global timeline frame through the same frame
source as export. It supports versions 1–4 and refuses to overwrite an existing
file. A version-3 timeline can also be created from a motion recipe with
[`motion compile-timeline`](MOTION.md#shader-transitions-with-compile-timeline).

Use `--backend gpu` with a GPU-enabled CLI build. The scenes must have identical
resolution and frame-rate values; scene paths must be safe relative paths. The
transition must fit within both selected clip ranges. The resulting duration
is `from.duration_frames + to.duration_frames - transition_frames`. During the
half-open overlap, both source clocks advance; transition progress is the
zero-based overlap frame divided by the overlap frame count. The next frame is
the incoming scene alone. Version 1 defaults to linear progress for compatibility
with existing projects. Version 2 defaults to HyperFrames' `power2.inOut`.
Add `"ease": "none"` or an explicit supported name to override either default.
The supported names are `none`, `linear`, `power0` through `power4`, `quad`,
`cubic`, `quart`, `quint`, `strong`, `sine`, `expo`, and `circ`; each non-linear family accepts
`.in`, `.out` or `.inOut`. An omitted direction means `.out`. Other GSAP ease
names and parameters are rejected. Easing changes visual transition progress;
audio crossfades remain linear in sample time. `shader` accepts `chromatic-split`,
`whip-pan`, `cinematic-zoom`, `gravitational-lens`, `sdf-iris`, `ripple-waves`, `light-leak`, `ridged-burn`, `crossfade`, or `flash-through-white`. Versions 1–3 retain the
flash default; version 4 uses crossfade. The effects use encoded RGB and opaque output; the
displaced samples use clamped bilinear filtering.

`crossfade` interpolates encoded RGB8 channels and outputs opaque alpha, matching
the shape of HyperFrames' layered RGB16 blend at this engine's current frame
precision. The transition produces opaque alpha at its encoded-RGB precision.

`sdf-iris`, `ripple-waves`, `light-leak` and `ridged-burn` accept an optional `accent`, specified as exactly
six hexadecimal digits with an optional `#` (for example `"#f04010"`). In v3/v4,
put it in the incoming scene's `transition`; in v1/v2, put it next to `shader`.
The custom dark color is accent × 0.35 and bright is min(1, accent × 1.5 + 0.2).
Without `accent` the upstream fixed default palette is used; it is not derived
from its default accent. Invalid or overlong values are rejected, unlike
upstream's more permissive parsing and gray fallback.

The iris defines the upstream reversed-edge `smoothstep` as the complement of
an ordered smoothstep; its progress endpoints are not guaranteed to reproduce
either source exactly. For ripple the undefined zero-length normalization is
defined as a zero direction. Browser/WebGL equivalence is outside this shader contract.
The light-leak effect applies its ACES tone curve even at progress zero, so its
first frame need not equal the unmodified source.
Ridged burn uses a bounded lattice calculated with portable software `sin` and
shared by CPU and GPU; its 257×257 float table is uploaded for GPU execution and
included in GPU memory accounting. It uses a defined inverse for the source's
reversed-edge smoothstep. The choice reduces CPU/GPU hash drift but does not
prove browser `mediump` or other-device equivalence.

If any source contains scene audio, the output contains AAC audio in the MP4.
All sources with audio must have matching sample rates and channel counts;
differing formats are rejected. Source audio uses its own scene
mixing and effects. The overlap applies complementary linear audio fades;
a scene without audio contributes silence.

Each source and destination boundary is independently rounded down to its
sample clock. At fractional frame rates the selected source and destination
windows can differ by one sample; the shorter window is used, leaving any
unmatched final destination sample silent. The implementation currently
requires at most 256 MiB for its combined float mix and PCM16 buffers; it does
not stream long-form PCM directly into the muxer.

It does not provide the other shader effects, browser/WebGL equivalence, temporal supersampling of the transition,
or frame caching. Versions 3 and 4 retain all captured project inputs and limit their
accounted resident input footprint to 512 MiB and audio snapshots to 16 GiB; clip and
audio-envelope provider residency is checked before and after each output frame.
The scene contribution is its serialized size, so object overhead, transient
decode peaks, renderer caches and opaque driver allocations are not included.
At most two renderers coexist,
and inactive renderers are released. Reported renderer peak GPU bytes are per renderer and do not
include opaque driver allocations. This command shares the hardware H.264 writer and staged publication with scene exports.
