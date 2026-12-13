# ClapperKit — Rust Video Creator & Editor

**Create and edit video with code or a coding agent.** Draw a character, animate a title, move a camera through a 3D scene, then combine the layers in one editable project.

[**Download v0.1.0-alpha**](https://github.com/theferrumborn/ClapperKit/releases/tag/v0.1.0-alpha) · CLI and 30 agent workflows · Rust 1.100+ · MIT OR Apache-2.0

[Install & connect your agent](INSTALL.md) · [Quick start](#quick-start) · [Agent workflow](#work-with-a-coding-agent) · [Gallery](#open-the-scenes) · [Benchmarks](#benchmarks) · [Rust SDK](#build-a-scene-in-rust) · [Documentation](docs/INDEX.md)

[![Make Space animated preview](gallery/previews/motion.gif)](gallery/motion.mp4)

*Make Space · [Watch the 6-second MP4](gallery/motion.mp4) · 1920 × 1080. [Open the scene](examples/gallery/motion/scene.json) or [change the headline](#change-the-headline).*

ClapperKit packages the RustVideo engine and tools. The command is `rve`. Your source files hold the artwork, timing, camera paths and asset references. You can review a change in Git, preview a single frame and export just the section you need.

## Quick start

[Install the macOS binary or build from source](INSTALL.md). For Codex, Claude Code, Cursor, Copilot and Gemini CLI, see [agent setup](INSTALL.md#c-connect-an-existing-agent).

From the source root, install the CLI with Rust 1.100 or newer and your platform's linker.

```sh
cargo install --locked --path apps/cli --bin rve --profile fast-release
```

If you already have the macOS archive, extract it and add its `bin` directory to your PATH. Run the following in a writable directory with a fresh `titles` path.

```sh
rve capabilities --json
rve motion init titles/ --template title --style paper
rve motion compile titles/motion.json --output titles/scene.json
rve preview titles/scene.json --frame 30 --output title.png
```

Open **title.png**. Edit the wording in **titles/motion.json** and compile to a new scene file to try another version. Run `rve motion templates` for more starting points.

## Work with a coding agent

Run this once in the project where you want the agent to work.

```sh
rve skills install
```

The installer creates one [entry skill](SKILL.md) in `.agents/skills/rustvideo`. It bundles 30 specialist guides and the reference pages. Choose another location with `--dir` if your agent looks elsewhere. Existing destinations are protected.

Try this brief in a coding agent that can run shell commands from the source root.

> Open the Make Space scene. Change the first headline to “MAKE TIME”. Keep the orbit, colors and timing intact. Show me frame 60 before and after. Save a separate revision and wait for my approval before exporting.

The agent can pick guides for each task. You can inspect the same selection yourself.

```sh
rve skills route "A silent explainer with animated typography and a 3D orbit"
rve skills show rve-kinetic-type
rve skills list
```

The router matches English and Turkish keywords locally. Your agent interprets the brief and makes edits. Review the [workflow catalogue](skills/README.md) if it misses a discipline. Rendering works offline after setup. Your agent may have its own network requirements.

## Change the headline

The same edit takes one [operation](examples/gallery/title.json). Run these commands from the source or extracted binary root.

```sh
rve edit examples/gallery/motion/scene.json \
  --ops examples/gallery/title.json \
  --output examples/gallery/motion/revised.json
rve preview examples/gallery/motion/revised.json --frame 60 --output after.png
```

| Original · frame 60 | Revision · frame 60 |
|---|---|
| ![Make Space for Ideas](examples/gallery/motion.png) | ![Make Time for Ideas](examples/gallery/revised.png) |

The operation targets `title-0`. The original scene stays intact, and the revision shares its assets. See [typed edits](docs/SCENE_EDIT.md) for changing layers, colors and animation tracks.

## Review and export

Check the revised scene and inspect the three preview sheets for composition, cuts and phone readability.

```sh
rve qa-check examples/gallery/motion/revised.json --deny-issues
rve preview-sheet examples/gallery/motion/revised.json --review --output review.png
```

For a closer look, `rve inspect` reports project identity, `rve diagnose` samples frames and `rve repair --dry-run` suggests manual fixes. Visual approval stays with you.

Once you like the result, export the first six seconds on a machine with a supported encoder.

```sh
rve render examples/gallery/motion/revised.json --range 0..180 --output motion.mp4
```

The end frame is exclusive. The exporter refuses to overwrite an existing movie.

## Open the scenes

Open a preview for the silent Full HD MP4. Titles link to editable scenes. If the file view offers a download, save the MP4 to play it locally. Both archives include an offline player. Open `gallery/index.html` in your browser after extraction.

| [Navigation Array](examples/gallery/hud/scene.json) · instrument animation | [The Orbital](examples/gallery/cinema/scene.json) · 3D camera and lighting |
|---|---|
| [![Animated navigation instruments](gallery/previews/hud.gif)](gallery/hud.mp4) | [![Lit 3D objects with graphic overlays](gallery/previews/cinema.gif)](gallery/cinema.mp4) |
| [Watch Navigation Array · 6 s](gallery/hud.mp4) | [Watch The Orbital · 6 s](gallery/cinema.mp4) |

### [Sky Steps](examples/gallery/sky-steps/scene.json) · 1080 × 1920 at 30 fps

[Watch Sky Steps · 3 s](gallery/sky-steps.mp4) · A small robot crosses three rooftops in a single tracking shot. The character and environment are built from procedural 3D meshes. [Read the Rust generator](tools/compose/examples/sky_steps.rs) in the source archive.

| Frame 8 | Animated preview | Frame 79 |
|---|---|---|
| ![Robot on the cyan platform](examples/gallery/sky-8.png) | [![Camera follows the robot](gallery/previews/sky-steps.gif)](gallery/sky-steps.mp4) | ![Robot reaches the amber platform](examples/gallery/sky-79.png) |

### [Geometry in Motion](examples/vector-study/scene.json) · 1920 × 1080 at 60 fps

[![Morphing geometry and a traced curve](gallery/previews/vector-study.gif)](gallery/vector-study.mp4)

[Watch Geometry in Motion · 3 s](gallery/vector-study.mp4)

The gallery includes six-second excerpts of Make Space, Navigation Array and The Orbital, plus the complete three-second Geometry in Motion and Sky Steps scenes.

<details>
<summary>Verify all five gallery movies against their scene clocks</summary>

From the source root, pass the directory containing the five original MP4 files.

```sh
cargo run --locked --profile fast-release -p rve-media-oracle --example verify_gallery -- gallery
```

The verifier decodes the movies, checks dimensions, frame counts, duration and every presentation timestamp, rejects static output and prints SHA-256 receipts.

</details>

## Build a scene in Rust

Use [rve-compose](docs/COMPOSE_REFERENCE.md) when a scene needs loops, custom geometry or a data-driven layout. This two-second example fades in a circle over the first 20 frames.

```rust
use rve_compose::prelude::*;

fn main() -> Result<(), String> {
    // Width, height, frames per second, total frames.
    Film::new(1280, 720, 30, 60)
        .name("minimal")
        .background(Color::hex("#101418"))
        .add(
            Layer::circle("dot", 640.0, 360.0, 80.0, Color::hex("#ff6a1a"))
                .animate(Animation::linear("opacity", [(0, 0.0), (20, 1.0)])),
        )
        .save("scene.json")
}
```

The SDK writes the same scene format the CLI can inspect and edit. Explore [procedural drawing](skills/rve-procedural-modeling/SKILL.md), [character continuity](skills/rve-character-continuity/SKILL.md) and [audio editing](docs/AUDIO_EDIT.md).

## Benchmarks

On this Mac, a 60-frame vector explainer exported in **0.378 s**. A 60-frame 3D shot with animated objects and type took **4.716 s**. Both timings include H.264 encoding and MP4 writing.

Apple M4 · 10 CPU cores · 8 GPU cores · 16 GB unified memory · Metal · VideoToolbox · optimized CLI. Median of three measured exports after one warm-up, persistent frame cache off. Throughput is exported frames per second of processing time.

| Editable example | Canvas | Frames | Full export | Throughput |
|---|---:|---:|---:|---:|
| [Geometry in Motion](examples/vector-study/scene.json) · vector animation | 1920 × 1080 | 60 | 0.378 s | 158.9 fps |
| [Make Space](examples/gallery/motion/scene.json) · moving type | 1920 × 1080 | 60 | 1.994 s | 30.1 fps |
| [Sky Steps](examples/gallery/sky-steps/scene.json) · vertical 3D | 1080 × 1920 | 60 | 3.433 s | 17.5 fps |
| [Navigation Array](examples/gallery/hud/scene.json) · animated instruments | 1920 × 1080 | 60 | 3.519 s | 17.1 fps |
| [The Orbital](examples/gallery/cinema/scene.json) · 3D and typography | 1920 × 1080 | 60 | 4.716 s | 12.7 fps |

**H.264 + AAC.** A separate, lightweight sync benchmark moves four small regions over a mostly static background. Four seconds of portrait video exported in **0.606 s**. Two seconds of 4K video exported in **1.077 s**. These figures describe the sync workload. Use the table above to estimate the cost of more complex artwork.

[Reproduce the runs, compare earlier builds and inspect GPU timings](benchmarks/README.md) · [Raw measurements](benchmarks/m4.json)

### Hardware coverage

| Hardware | Local runtime status |
|---|---|
| Apple M4 CPU and integrated GPU | Tested together on macOS. The table uses GPU rendering. |
| AMD CPUs and Radeon GPUs | Hardware benchmarking is planned. |
| Intel CPUs and integrated or Arc GPUs | Hardware benchmarking is planned. |
| NVIDIA GPUs and NVENC | Hardware benchmarking is planned. |

Have a machine we haven't measured? Run the [same scenes](benchmarks/README.md) and open a hardware report. We welcome successes, fallback reports and failures. Reproducible results can be added here after review.

## What ships today

| Area | Public alpha |
|---|---|
| Authoring | Motion templates, Scene35 documents, Rust SDK and local agent skills |
| Visuals | 2D vectors and typography, layered parallax, 3D geometry and mixed compositions |
| Editing | Typed file edits, timeline operations, audio, captions, previews and QA through the CLI |
| Rendering | GPU-first with CPU support for compatible scenes. No browser or external FFmpeg executable required |
| Export | Hardware H.264 with optional AAC audio in MP4. AV1 is opt-in via `av1-export` |
| Desktop editor | Outside this release |

The current scene format is **Scene35**. Keep the seed, assets, lockfile and render settings with your project. Output can vary with GPU drivers and hardware encoders.

**macOS on Apple silicon** is the first tested target. H.264 uses Apple VideoToolbox through Rust bindings. Audio encoding and MP4 packaging run in Rust. The macOS binaries are ad hoc signed and have no Apple notarization.

**Linux and Windows** are experimental source builds. [Follow the native build and test jobs](https://github.com/theferrumborn/ClapperKit/actions/workflows/portable.yml). The default builds support scene authoring and previews. Hardware H.264 on supported x86-64 systems requires the `vendor-h264` feature and compatible drivers. Check the build with `rve capabilities --json` and a short export.

## Documentation and contributions

[CLI reference](docs/CLI_REFERENCE.md) · [Scene format](docs/SCENE_REFERENCE.md) · [Motion](docs/MOTION_REFERENCE.md) · [Rust SDK](docs/COMPOSE_REFERENCE.md) · [Frame review](skills/rve-frame-review/SKILL.md)

A good first contribution is a small, editable scene that demonstrates one technique. Include the command, the frame to inspect and the asset licenses. See [contributing](CONTRIBUTING.md) and [security reporting](SECURITY.md).

## License

RustVideo code is available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. [Third-party notices](NOTICE.md) cover external components and fonts. This independent project has no affiliation with or endorsement from the Rust Project or Rust Foundation.
