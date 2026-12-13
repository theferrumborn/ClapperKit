# A swallow animated on twos

The four wing drawings share one attachment on the bird's back. At 24 fps the scene holds each drawing for two output frames. A downstroke and recovery take eight frames together. The bird and orthographic camera travel two units to the right every frame, leaving the bird steady on screen as the marsh moves left. The reusable bird composition has its own four opacity tracks with step easing. Draw order, the camera track and the soundtrack clock can be edited independently.

Edit the named paths in [flight.svg](flight.svg) to change the silhouettes. Edit the opacity keys of `wing-high`, `wing-level`, `wing-low` and `wing-fold` together when changing the rhythm. At each transition turn the outgoing drawing off and the incoming drawing on at the same frame. A camera-speed change belongs on the camera track. To keep the actor in the same part of the screen during a speed change, adjust its translation too.

```sh
rve validate examples/swallow-flight/scene.json
rve preview-sheet examples/swallow-flight/scene.json --range 0..8 --count 8 --columns 4 --output flight-first-eight.png
```

The [four key poses](poses.png) correspond to frames 0, 2, 4 and 6. To verify motion, check frames 0 and 1 as well. The wing contour should hold while the reeds move left. At frame 2 the contour should change. This adapts the drawing exposure workflow from the [OpenToonz Xsheet manual](https://opentoonz.readthedocs.io/en/latest/working_in_xsheet.html). All artwork in this example is original editable vector geometry.
