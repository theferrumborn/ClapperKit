# Readable 2D acting

Use the actual shot, intended viewing size and available rig parts. Record the shot's visual action before choosing a palette or adding detail. Decide which silhouette, hand or object communicates that action, and reserve clear space around it in the start, contact and recovery poses.

1. At the intended crop, inspect the character as a filled silhouette and against the actual background. Separate the gesture from the body with negative space where the action needs it. Check the fingers or prop attachment at phone size if that detail carries the plot. Keep stable proportions and identifying features across views, and check each planned angle separately.
2. Put rotations at joints and check the parent chain before modifying a part's artwork. Establish a neutral pose as the common reference, then build anticipation, contact and recovery poses around the event. For a reach, compare the wrist and prop at contact and inspect an in-between frame for a kink or unexpected intersection. If an occlusion is needed, choose the visible draw order for that pose and review the resulting joints. Godot's cutout guidance explains pivot placement, rest poses and separating transform hierarchy from visual order. [Godot cutout animation](https://docs.godotengine.org/en/stable/tutorials/animation/cutout_animation.html)
3. Compare successive poses in a single viewport or adjacent frames and follow the hand, head and prop paths. Sample both sides of any stepped visibility change. Frame overlays or sheets are inspection aids, and the final movement still needs playback. This is related to OpenToonz's onion-skin workflow for viewing drawings and their transformations over time. [OpenToonz drawing animation](https://opentoonz.readthedocs.io/en/latest/drawing_animation_levels.html#using-onion-skin)
4. Give the focal action a clear light/dark separation from nearby shapes. When a color communicates a choice, ownership or state, add a second cue such as shape, position, label or motion. Inspect contrast against the actual moving background and captions at delivery size. W3C recommends a non-color cue when color conveys information. [W3C use of color](https://www.w3.org/WAI/WCAG22/Understanding/use-of-color.html)
5. Keep the cast sheet's identifiers and anatomical hand names. Note the frames, layer IDs and corrective edit for each issue. Preview using the production skill when media operations are authorized.

## Work through the included rig

In `examples/rig-study/scene.json`, the root layer `main-actor` instantiates the `signal-robot` composition. The composition has a neutral `idle` pose at frame 0, `anticipate` at frame 24, `reach` at frames 60 and 64, and `lift` at frame 96. Examine frames 24, 42, 59, 60, 61 and 96, plus any additional in-betweens where the reach looks unclear.

At frame 60, compare `hand-right`, `hand-joint-marker`, `token-standing` and `token-held`. The latter attaches to the `hand-right` bone. The standing and held token variants switch at the pickup, so inspect frames 59–61 for a visible jump or doubled token. Check whether `arm-right` and `forearm-right` read clearly against `body` through the reach, and whether the token separates from both the hand and background. This is an original rig fixture for checking the method; its appearance and perceptual readability still need visual review. See `examples/rig-study/README.md` and `docs/RIGS.md` for the actual rig representation and pose semantics.

For a trace of two poses, use `rve preview-sheet examples/rig-study/scene.json --frame 59 --frame 60 --onion --output contact-overlay.png` with a fresh path. This mixes complete frames, including the background. Inspect an ordinary frame pair as well to tell which drawing came first. For an approved dialogue take with authored or externally aligned mouth timings, see the [editable mouth-layer example](../../examples/mouth-cues/README.md).

## Hold drawings while the camera moves

For hand-drawn action, choose the pose-change cadence independently of the delivery frame rate. At 24 fps two frames per drawing give 12 drawing exposures per second. At 60 fps the same 12-per-second cadence takes five output frames per drawing. A contact or sharp turn can justify changing the exposure length locally. Hold the drawing selection with step opacity on alternate artwork, and animate the character's travel and the camera on their own tracks. Inspect consecutive output frames on both sides of a pose change. The attachment point should remain stable relative to the body while objects in the environment keep moving. See the [swallow flight scene and four editable poses](../../examples/swallow-flight/README.md).

To follow a reach across two drawings, run this on the rig study with a fresh output path:

```sh
rve preview-sheet examples/rig-study/scene.json --frame 24 --frame 60 --pose-trace --output reach-trace.png
```

Trace the wrist from the anticipation pose to contact. Equal brightness at the same pixel appears gray. A bright mark moving across a dark background leaves red at its first position and cyan at its second. A dark mark on a light background reverses those colors. Swap the input frames to reverse the channels. Camera motion also registers, and changes between colors of equal brightness may disappear. Inspect the two ordinary frames alongside the trace when checking a specific hand, prop or color. The review technique draws on [Krita's before/after color controls](https://docs.krita.org/en/reference_manual/dockers/onion_skin.html).
