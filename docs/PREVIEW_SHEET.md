# Full-resolution preview sheets

For editorial inspection, `rve preview-sheet scene.json --review --output review.png`
writes separate `review-beats.png`, `review-cuts.png` and `review-phone.png` grids.
It renders the sorted union of the beat and cut times once, scaling a single
source frame into every matching cell before advancing. Repeated cells keep
their requested positions. Each scaled grid has its own 64 MiB pixel limit.
The full-resolution manual sheet below uses a separate allocation check.

`rve preview-sheet SCENE --frame N [--frame N ...] --columns N --output OUT.png`
renders the requested scene frames in the supplied order into one row-major PNG.
Frame indices are zero-based; cells fill left to right, then top to bottom,
starting at the sheet's top-left corner.
Repeated indices are permitted. Each cell keeps the scene's original resolution;
the final row's unused cells are transparent. The JSON result records frame
indices, cell and sheet dimensions, backend and actual GPU adapter when present.
It renders without using the frame cache. The source scene and its input assets
remain the project inputs and cannot be used as the output path.

```sh
rve preview-sheet scene.json --frame 0 --frame 30 --frame 60 --frame 90 \
  --columns 2 --output sheet.png --backend cpu
```

Alternatively, repeat `--time` with nonnegative integer, decimal or rational
seconds. Times are mapped exactly to `floor(time × scene FPS)` in the order
given; duplicates are retained, and the exact scene end is outside the scene.
Use either `--frame` or `--time` for a sheet, not both. The JSON report includes
the resolved frames and, for time-based requests, reduced rational timestamps
and `floor-to-containing-frame` as the selection policy. Existing frame-based
report fields are unchanged.

```sh
rve preview-sheet scene.json --time 0 --time 1001/30000 --time 1.5 \
  --columns 2 --output sheet-by-time.png --backend cpu
```

The command accepts 1–16 frame indices and 1–frame-count columns (default 1). It rejects
out-of-range indices, axes above 16,384 pixels, arithmetic overflow, or a sheet
plus one live RGBA frame over 64 MiB before rendering. Allocator capacity is
checked again after reservation. A 2×2 grid of 1920×1080 frames fits the stated
buffer limit; larger grids may be rejected. There is no implicit resampling or
cell captioning. The allocated frame's actual capacity is checked after the
renderer returns it, so an allocator can transiently exceed the estimate before
the command rejects the result. The 64 MiB allowance covers these two pixel buffers only;
renderer internals, image encoding, process memory and GPU drivers have separate
limits and are not bounded by this figure. All frames are rendered before the
PNG is atomically published, so a failure leaves an existing output untouched.
As with other CLI output checks, concurrent external file mutations are not
proven atomic. A contact sheet is an inspection aid, not visual approval.

## Range selection, onion skin and pose trace

`--range START..END` (half-open) or `START..=END` with `--count N` selects N
evenly spaced frames, first and last included, instead of repeating `--frame`.
`--onion` blends the selected frames with equal weight into one image of the
scene's size, for reading a motion arc at a glance. The blend averages encoded
8-bit values and is not a linear-light composite. `--pose-trace` compares two
selected frames in one image: the first frame's luma is placed in red and the
second's in cyan.

```sh
rve preview-sheet scene.json --range 0..90 --count 12 --columns 4 --output strip.png
rve preview-sheet scene.json --range 30..=60 --count 6 --onion --output onion.png
```

## Golden-frame snapshots

`rve snapshot SCENE --dir goldens/ --frame 0 --frame 45` (or `--range` with
`--count`) renders each frame and compares it with `goldens/frame-NNNNNN.png`.
A missing golden is written; `--update` rewrites all of them. A frame passes
when no channel differs by more than `--tolerance` 8-bit levels (default 2);
pixels transparent in both images are equal. Any mismatch or size change makes
the command exit non-zero with the per-frame report. At most 16 frames per run.

## PNG sequences, bench, doctor and explain

`rve sequence SCENE --range 0..90 [--step 2] --dir frames/` writes one new
lossless `frame-NNNNNN.png` per selected frame and never replaces a file. The
range may cover at most 300 seconds of scene time. `rve bench SCENE --frame F
--runs N` reports renderer setup time and the first/min/median/max render time
of one frame without writing output. `rve doctor [SCENE]` reports the build's
features and, for a scene, whether it opens and validates.

`rve sequence` and `rve bench` accept `--scale S` with S in (0,1] for draft
review: the scene is nested unchanged on a canvas S times the size (even
dimensions) and rendered there, using the same path as `rve recanvas`, so the
scenes that command rejects cannot be drafted. `rve explain PATH` describes
one scene-schema field by dotted path (`rve explain layers.transform.x`,
`rve explain layers.content` for the content variants, no path for the root
fields); `--version N` selects an older schema.


## Visual regression workflow

`dev/check-visual-goldens` repeats the stored golden-frame comparison across
the example scenes. What was run, on which backend and when is recorded in the [ledger](FIVE_FRAMEWORK_SCOPE.md).
