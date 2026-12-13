# Motion / HyperFrames-style vertical slice

This example is the first native-Rust slice of the agent-native motion-graphics
authoring layer. It is deliberately a small JSON surface above Scene35, not an
HTML/CSS/JS runtime and not a browser-compatible renderer.

## Use it

```sh
# Compile the compact composition to a validated Scene35 scene.
cargo run -p rve-motion --locked -- \
  compile examples/motion-hyperframes-slice/motion.json \
  --output examples/motion-hyperframes-slice/scene.json

# Inspect the frozen engine document.
rve validate examples/motion-hyperframes-slice/scene.json

# Preview or render with the existing engine.
rve preview examples/motion-hyperframes-slice/scene.json \
  --frame 100 --backend cpu --output /tmp/motion-frame.png
rve render examples/motion-hyperframes-slice/scene.json \
  --backend cpu --speed 10 --threads 2 \
  --output /tmp/motion-slice.mp4
```

The compiled scene is 640×360 at 30 fps, 183 frames (6.1 s), with three scenes and two
fade-through-background transitions. `assets/NotoSans-Regular.ttf` is copied
from the existing example font set and is covered by `assets/OFL.txt`.

## Authoring surface

`motion.json` contains:

- canvas, fps, background and design tokens (`text`, `accent`, `muted`);
- one font path relative to the compiled scene;
- scenes with a duration and an optional incoming fade transition;
- text, rect and circle elements with a position, color, optional entrance/exit
  and simple scalar property tracks;
- deterministic compilation to one Scene35 layer per element.

The current slice intentionally has no captions, audio-reactive animation,
scene templates, MCP tool, or live editing UI. Those are the next layers, not
part of this example.
