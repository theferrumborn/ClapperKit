# Open horizons — native Canvas text example

`document.json` is an editable original typography example: 1920×1080, 30 fps,
180 frames (six seconds). It uses the included Noto Sans font and license. It
is an authoring example, not a rendered video, professional showcase, or proof
of runtime output. Its labeled text uses absolute `y` and opacity tracks; edit
text, colors, font sizes, anchors and keyframes in the source.

Run the following only when the relevant work is authorized. These commands
are documented from source and have not been executed for this example. From
the repository root, with a compatible existing `rve`:

```sh
rve canvas-init examples/canvas-native-text/new-document.json --name 'New composition' --width 1920 --height 1080 --fps-numerator 30 --fps-denominator 1 --duration-frames 180
rve canvas-inspect examples/canvas-native-text/document.json
rve canvas-compile examples/canvas-native-text/document.json examples/canvas-native-text/scene.json --record-source
rve inspect examples/canvas-native-text/scene.json
rve validate examples/canvas-native-text/scene.json
```

The first command creates a separate blank document; it does not change this
example. Use fresh output names. Keep the source, output Scene and `fonts/`
together and preserve the font license. Source and sidecar publication is not
atomic with scene publication.

Preview and export create media; do not run these under the current no-render
instruction:

```sh
rve preview examples/canvas-native-text/scene.json --frame 30 --output examples/canvas-native-text/preview-030.png --backend cpu
rve render examples/canvas-native-text/scene.json --output examples/canvas-native-text/output.mp4 --backend cpu
```

Review decoded frames and timing before treating any export as usable. New
video outputs must be at most 300 seconds unless explicitly authorized. For
the supported text operations, GUI boundaries and limitations, read the
Canvas text guide.
