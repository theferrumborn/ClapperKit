# The Observatory Wakes

An editable, 10-second Scene35 concept combines a lit low-poly planet, moon,
indexed orbital ribbon, animated camera push, small HUD readouts and a title
reveal. Geometry, lighting, motion and composition use existing engine types.
The planet is a solid-color sphere with diffuse/specular shading; it has no
texture, atmosphere, emissive/PBR material or real starfield. The stars are a
small set of static 2D circles. The scene is a technical creative study, not a
professional quality claim.

Regenerate the indexed orbit ribbon and `scene.json` from the editable layout into a new directory with:

```sh
cargo run -p rve-compose --example studies -- observatory artifacts/my-observatory
```

From the repository root, validate and inspect representative CPU/GPU previews
with a current CLI binary. Keep generated outputs on the selected work volume:

```sh
artifacts/visual-showcase-release-bin/rve-apex-fix validate examples/observatory-study/scene.json
artifacts/visual-showcase-release-bin/rve-apex-fix preview examples/observatory-study/scene.json --frame 150 --backend gpu --no-cache --output artifacts/observatory-study-v1/frame-150.png
```

The declaration validates and frames 0, 150, and 299 have GPU previews. Frame
150 also has a CPU preview; the largest channel difference on this host was 4.
After one layout retry, an independent AI review still observed the title
overlapping the planet and orbital ring at frames 150 and 299. Do not treat
these previews as an accepted composition; no video export was started for
this study. The current authored duration is ten seconds. External human visual
approval remains necessary for aesthetic acceptance.
