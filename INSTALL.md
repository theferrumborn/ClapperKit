# Install ClapperKit and connect a coding agent

The command is `rve`. Choose **A** for the ready-to-run Apple silicon package or **B** to build from source. Then follow **C** in the project your agent will edit. You can also use the CLI directly without an AI account.

[Get the release files and SHA256SUMS](https://github.com/theferrumborn/ClapperKit/releases/tag/v0.1.0-alpha). Use the named source archive for the instructions below. GitHub also generates archives with different top-level directory names.

## A. Use the macOS arm64 archive

Start in a fresh directory containing the binary archive and the trusted release checksum list. These commands use the current directory for installation. Keep it in a permanent location with enough space for your projects.

```sh
uname -sm
shasum -a 256 rustvideo-macos-arm64-0.1.0-alpha.tar.gz
```

Expect `Darwin arm64`. Compare the full digest with the entry for this filename in `SHA256SUMS` before extraction. Stop on a mismatch. The macOS alpha has ad hoc signatures and has not been notarized by Apple. If macOS blocks it, use the source build or wait for a notarized package. Keep system security settings enabled.

```sh
test ! -e rustvideo && tar -xzf rustvideo-macos-arm64-0.1.0-alpha.tar.gz
```

If the name already exists, choose a new directory before continuing. Both archives extract to a folder called `rustvideo`. Keep separate copies.

```sh
cd rustvideo
export PATH="$PWD/bin:$PATH"
command -v rve
rve capabilities --json
```

This sets PATH for this shell. To keep it across terminal sessions, run `printf 'export PATH="%s/bin:$PATH"\n' "$PWD"` here and copy the printed line once into your shell startup file (usually `~/.zshrc` on macOS). Start a new terminal. Keep the extracted folder in place. The archive also contains `bin/rve-media-oracle`, examples, guides and the [offline gallery](gallery/index.html). No Rust toolchain is needed to run these binaries.

## B. Build the CLI from source

Install stable Rust 1.100+ with Cargo and the platform linker. On macOS, install Apple's Command Line Tools if needed. Extract the source archive into a separate empty directory and run the following from the folder containing the workspace Cargo.toml.

```sh
rustc --version
cargo install --locked --path apps/cli --bin rve --profile fast-release
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
command -v rve
rve capabilities --json
```

Cargo normally installs into `~/.cargo/bin`. If you set `CARGO_INSTALL_ROOT`, use its bin directory instead. The first build downloads dependencies. This command installs the CLI only. Keep the source checkout for the Rust authoring SDK and gallery verification examples. Apple silicon is the tested release target. On another platform check the reported capabilities before promising hardware export.

### Windows and Linux

On x86-64 Windows, install the Rust MSVC toolchain and Visual Studio Build Tools with Desktop development with C++ and a Windows SDK for the linker. In PowerShell, from the source root, run the following commands.

```powershell
cargo install --locked --path apps/cli --bin rve --profile fast-release
Get-Command rve
rve capabilities --json
```

If PowerShell cannot find the executable, restart the terminal or use `& "$HOME\.cargo\bin\rve.exe" capabilities --json` with the default Cargo install location. In the following examples use `Get-Command rve` wherever a POSIX shell uses `command -v rve`.

On x86-64 Linux, install a system linker and standard development tools (for example the Ubuntu package `build-essential`) and follow the Cargo steps above. Both systems use the same project-local skill commands. Hardware video export on these platforms is experimental and requires an additional build feature and compatible drivers. The default CLI build and scene tests do not verify a hardware encoder.

## C. Connect an existing agent

Open the **same project folder** in the agent and terminal. Use the extracted package root for the sample edit below, or a new empty folder for your own work. The agent needs read access to the scene, permission to create outputs and a terminal in the environment where the executable is installed. A browser chat without a connected workspace cannot run the local command. No model key or MCP server is required by this integration.

Choose **one** project-local install command. Agents that share the same skill directory can use a single copy. Check your client's documentation for version and workspace trust requirements.

| Agent | Run in your project root |
| --- | --- |
| [OpenAI Codex](https://developers.openai.com/codex/skills/) | `rve skills install` |
| [Claude Code](https://code.claude.com/docs/en/skills) | `rve skills install --dir .claude/skills/rustvideo` |
| [Cursor](https://cursor.com/docs/context/skills) | `rve skills install --dir .cursor/skills/rustvideo` |
| [GitHub Copilot](https://docs.github.com/en/copilot/how-tos/copilot-on-github/customize-copilot/customize-cloud-agent/add-skills) | `rve skills install --dir .github/skills/rustvideo` |
| [Gemini CLI](https://geminicli.com/docs/cli/tutorials/skills-getting-started/) | `rve skills install --dir .gemini/skills/rustvideo` |

The default destination is `.agents/skills/rustvideo`. Each destination contains one entry file named `SKILL.md` with 30 specialist guides and reference material under `references/`. Existing destinations are protected. For upgrades, install into a separate temporary project, compare the two directories and preserve local edits before switching. Decide whether to commit the project-local files for teammates. Each teammate still needs the CLI.

Restart the agent session or reload skills. For a client with no skill discovery, paste this instruction into the session or append it to the project's existing agent instructions, adjusting the path if needed.

> For video work, read .agents/skills/rustvideo/SKILL.md first. Run rve capabilities --json in this workspace. Route my brief with rve skills route and read the suggested guides. Preserve originals and show a preview before exporting.

### Check the connection

Ask the agent to run these commands in its own terminal and report the resolved path, platform, GPU availability, codec and selected guides.

```sh
command -v rve
rve capabilities --json
rve skills list
rve skills route "A silent explainer with animated typography and a 3D orbit"
rve skills show rve-kinetic-type
```

The CLI selects guides locally. Your agent interprets the brief and writes the project files. To verify discovery, also ask it for the exact path of the entry file it read. A successful CLI command alone does not prove automatic skill loading.

### Make something new

In a fresh project, try this message in English or your own language.

> Use the rustvideo skill. Make a silent six-second title for a science exhibition called NIGHT SHIFT. Start with a fine orbit line. Let the type settle as a small moon crosses the lettering. Keep the title legible on a phone. Save editable inputs in a new folder. Show me the first readable title, the overlap and the final composition. Wait for approval before rendering.

For a manual smoke check, create a separate starter project. These commands produce a template and a still preview. The agent supplies the custom design.

```sh
rve motion init titles/ --template title --style paper
rve motion compile titles/motion.json --output titles/scene.json
rve preview titles/scene.json --frame 30 --output title.png
```

### Edit an existing project

From the extracted package or source root, ask the agent to make a specific change.

> Read examples/gallery/motion/scene.json. Change MAKE SPACE to MAKE TIME. Keep the second line, camera, colors and timing. Save a separate revision beside the original so its relative assets resolve. Show both versions at frame 60 and explain exactly what changed. Stop before export.

Compare its work with the [reproducible edit](README.md#change-the-headline). For your own scenes, ask for inspection and a dry run first. Substitute your actual path for the sample.

```sh
rve inspect examples/gallery/motion/scene.json
rve diagnose examples/gallery/motion/scene.json
rve repair examples/gallery/motion/scene.json --dry-run
```

Review the proposed changes. Follow [review and export](README.md#review-and-export) on the revision. Check the beats, cuts and phone sheets, then approve a short render. Ask the agent to report the output path, dimensions, frame count and which checks actually ran. Keep the editable files alongside the export. Limit each new video to 300 seconds.

## Troubleshooting

- **Works in Terminal only.** Run `command -v rve` there and give the agent that absolute path. Desktop apps may inherit a different PATH. Restart after changing settings.
- **Remote agent or container.** Install or build the CLI inside that environment. A remote Linux runner cannot execute the Mac binary. Share only the required project files.
- **Skill missing.** Check the workspace root, the exact destination and the client's trust settings. Open the installed SKILL.md explicitly if discovery fails. Avoid duplicate copies in paths the same client scans.
- **Different guide or feature set.** Compare the executable paths and capabilities in both terminals. Refresh the installed guide copy when changing CLI versions.
- **Export unavailable.** Read `rve render --help` and the capability report. Start with a still preview and use a machine with a supported encoder for the final video.
- **File already exists.** Choose a new project folder or output name. Keep earlier revisions until you have reviewed the result.
