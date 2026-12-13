# ClapperKit — Rust Video Creator & Editor

**Public alpha · CLI and agent skills · 2D, 2.5D and 3D animation**

ClapperKit is the working title for the RustVideo engine and tools. The CLI is `rve`. Compose flat artwork, layer it for parallax, stage 3D objects or combine them in a single editable project.

Animate on a frame clock, inspect the result and export a local MP4. An agent can work with the same scene files and commands you use. The default workflow runs offline once dependencies are installed. No account, model API or external media executable is required.

The current scene format is **Scene35**. RustVideo is an independent project. It is not affiliated with or endorsed by the Rust Project or Rust Foundation.

![Make Space motion study](examples/gallery/motion.png)

## First minute

Use Rust 1.100 or newer and the platform linker. From the source root, install the CLI with one command.

```sh
cargo install --locked --path apps/cli --bin rve --profile fast-release
```

For a prebuilt archive, verify its SHA-256, extract it and put its bin directory on PATH. Local builds are unsigned. Start in an empty working directory with the CLI on PATH.

```sh
rve capabilities --json
rve project new demo --style flat-vector
rve inspect demo/scene.json
rve preview demo/scene.json --frame 0 --output first.png
rve diagnose demo/scene.json
rve repair demo/scene.json --dry-run
```

The last command suggests changes. Edit a copy and review the result. Use a new output path for each movie. For a ready-made scene, run the following from the source root.

```sh
rve qa-check examples/gallery/motion/scene.json --deny-issues
rve preview-sheet examples/gallery/motion/scene.json --review --output review.png
rve render examples/gallery/motion/scene.json --range 0..180 --output motion.mp4
```

Inspect the beats, cuts and phone sheets before rendering. Automated checks can miss creative defects.

## Agent setup

```sh
rve skills install
rve skills list
rve skills route "silent 2D character animation"
rve skills show rve-character-drawing
```

Install once per project. The CLI creates a single [entry skill](SKILL.md) in .agents/skills/rustvideo, with 30 specialist workflows and reference material. Existing destinations are refused. Use --dir for a different location. Routing uses local English and Turkish keywords. Review the selection against the [skill catalogue](skills/README.md). Rust examples require the matching source tree.

## Editable gallery

| Study | Source | Technique |
|---|---|---|
| Make Space | [Motion](examples/gallery/motion/scene.json) | Typography and layered vector artwork |
| Navigation Array | [HUD](examples/gallery/hud/scene.json) | Animated instruments and readouts |
| The Orbital | [Cinema](examples/gallery/cinema/scene.json) | Native 3D, lighting and camera motion |
| Swallow | [Flight](examples/swallow-flight/scene.json) | Short illustrated animation cycle |
| Geometry in Motion | [Vector](examples/vector-study/scene.json) | Shape animation and a traced curve |

![Navigation Array](examples/gallery/hud.png)
![The Orbital](examples/gallery/cinema.png)

The scene files are authoritative. For the first three studies the distributed excerpts use frames 0 through 179. The other two use the complete scene.

To audit a downloaded gallery from the source root, pass the directory containing the five MP4 files. The verifier decodes each movie, checks dimensions, frame counts, duration and every presentation timestamp, rejects static output and emits SHA-256 receipts. Visual acceptance remains a human review.

```sh
cargo run --locked --profile fast-release -p rve-media-oracle --example verify_gallery -- gallery
```

## Platform boundaries

- macOS on Apple silicon is the first preview target. GPU rendering uses the system graphics stack. CPU rendering is available for compatible scenes. H.264 uses Apple VideoToolbox through Rust bindings. Audio encoding and MP4 packaging run in Rust.
- Linux and Windows builds are experimental. Hardware H.264 on supported x86-64 systems requires the vendor-h264 feature, a compatible driver and runtime validation. Use capabilities and a short export before planning a batch. AV1 export is opt-in via av1-export.
- GPU results may differ across drivers. Keep the seed, editable assets, lockfile and export settings. The alpha does not promise identical compressed bytes across machines.
- This release covers the CLI and skills. Desktop editing is outside this release. Existing project formats and command flags may evolve.

## Explore

[Commands](docs/CLI_REFERENCE.md) · [Scene](docs/SCENE_REFERENCE.md) · [Motion](docs/MOTION_REFERENCE.md) · [Compose SDK](docs/COMPOSE_REFERENCE.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

RustVideo source is dual licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). See [third-party notices](NOTICE.md) for external code, fonts and source access.
