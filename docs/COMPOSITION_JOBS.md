# Composition registry and variant jobs

The CLI composition registry groups editable Motion source documents under
stable IDs. It declares typed public input properties, resolves values through
Motion's existing variables and bindings, compiles a scene, and prepares a
bounded plan for multiple variants. It is a Rust-native authoring workflow
inspired by Remotion compositions; it does not execute JavaScript or claim
Remotion API compatibility. No video is produced by these commands.

These source changes have not been built or executed in the current session.

## Authoring format

A registry is a JSON object with `version: 1` and one or more compositions.
A composition source is either `{"kind":"file","path":"motion.json"}`
or `{"kind":"inline","document":{...}}`. File paths are plain,
project-relative paths rooted at the registry's directory. Component files,
font and asset paths in a Motion file resolve from that Motion file's directory;
inline sources resolve them from the registry's directory. An optional
`expected_source_hash` pins the raw file bytes, or the compact JSON bytes of
an inline source, to a lowercase 64-character BLAKE3 digest.

Each property declares an ID, type and default. The ID and type must match
one variable declared by its Motion source. A registry's default is passed as
that variable's value; a variant can override it. Motion's own declarations,
bindings and validation still apply, including variable enum options and
existing path restrictions. Supported types are `string`, `color`, `number`,
`boolean`, `enum`, `font` and `image`. Numbers can specify finite inclusive
`min` and `max`; enums provide unique `options`; `max_bytes` bounds the JSON
encoding of a value. Other optional schema fields cannot be supplied.

For example, this `registry.json` references a sibling `motion.json`:

```json
{
  "version": 1,
  "compositions": [{
    "id": "intro",
    "source": {"kind": "file", "path": "motion.json"},
    "properties": [
      {"id": "headline", "type": "string", "default": "Hello", "max_bytes": 256},
      {"id": "length", "type": "number", "default": 300, "min": 1, "max": 9000}
    ]
  }]
}
```

The Motion source can bind the same variables to content and metadata fields:

```json
{
  "format_version": 1,
  "name": "Intro",
  "width": 1920,
  "height": 1080,
  "fps": {"numerator": 30, "denominator": 1},
  "background": "#101010",
  "theme": {"text": "#ffffff", "accent": "#ffb76b", "muted": "#888888"},
  "font": {"path": "assets/font.ttf", "family": "Noto Sans"},
  "variables": [
    {"id": "headline", "type": "string", "default": "Hello"},
    {"id": "length", "type": "number", "default": 300}
  ],
  "bindings": [
    {"pointer": "/scenes/0/elements/0/text", "variable": "headline"},
    {"pointer": "/scenes/0/duration_frames", "variable": "length"}
  ],
  "scenes": [{
    "id": "main", "duration_frames": 300,
    "elements": [{"id": "title", "kind": "text", "x": 96, "y": 120,
      "text": "Hello", "size": 96, "max_width": 1400}]
  }]
}
```

The duration above changes when `length` changes. Width, height and frame rate
can likewise be bound to declared variables. The result reports the values
actually emitted by the native compiler, including nested scenes and
crossfade overlap; it does not estimate metadata from a separate formula.
Integer fields such as frame counts require JSON integer values. Scene bounds
and validation rules still apply after substitution.

## CLI

```sh
rve compositions list project/registry.json
rve compositions inspect project/registry.json intro --props project/values.json
rve compositions plan project/registry.json project/jobs.json --output project/plan.json
rve compositions compile project/registry.json intro --props project/values.json --output project/scene-intro.json
```

`values.json` is an object such as `{"headline":"Merhaba", "length":450}`.
To plan two variants, `jobs.json` can contain:

```json
{
  "version": 1,
  "jobs": [
    {"composition_id":"intro", "variant_id":"tr", "props":{"headline":"Merhaba"},
     "scene_file":"scene-tr.json", "video_file":"video-tr.mp4"},
    {"composition_id":"intro", "variant_id":"en", "props":{"headline":"Hello"},
     "scene_file":"scene-en.json", "video_file":"video-en.mp4"}
  ]
}
```

Scene and video destinations are plain filenames relative to the corresponding
Motion source directory. They must be distinct across the plan and absent when
planning; comparison folds case conservatively for portability. Compile writes
a new `.json` file exclusively in that source directory so its relative asset
paths still resolve. It never overwrites an existing output. Plan optionally
writes a new JSON file and refuses to place it at a planned destination.
The output directory must already exist.

Plans record each resolved input object, source hash, normalized expanded
component-source hash, exact pretty-printed scene hash, compiled metadata and
diagnostics. Each job also lists the path, byte length and BLAKE3 digest of any
WAV captured for reactive analysis. `compile` accepts `--expected-source-hash`,
`--expected-expanded-hash` and `--expected-scene-hash`; mismatches fail before
publication. Expanded identity is based on the parsed Motion object after
component definitions are included, not a hash of raw component-file bytes.
Normal CLI errors remain explicit for unknown props, variable declarations,
unrepresentable parameters and source/scene validation failures.

Each job reports `requires_long_render_authorization` when its exact rational
duration exceeds 300 seconds. Planning such a project does not render it; do
not start a new video job beyond 300 seconds without explicit user permission.

## Snapshot and limits

The registry and source documents are bounded to 1 MiB each; at most 128
compositions, 256 properties per composition and 128 batch jobs are admitted.
Expanded source and compiled scene are each limited to 16 MiB. A plan charges
up to 96 MiB of aggregate source/expanded/scene bytes, 500,000 keyframes and
100,000 layers. These bound admitted content and work; they are not measured
peak-memory guarantees.

Reactive analysis across an entire plan shares captured WAV snapshots and
identical frame-clock windows. Its distinct input snapshots have a separate
96 MiB aggregate byte budget; unique windows have a one-million-frame budget,
and decoded sample work is limited to eight times the configured analysis byte
budget. A read-only, rooted file descriptor checks the remaining byte budget
before allocating and retains immutable in-memory WAV bytes; planning does not
create a project audio cache or temporary files. A standalone compile or
timeline uses a 256 MiB aggregate analysis-input cap and the same
one-million-frame limit. These bound snapshot inputs and work; peak memory and
latency have not been measured.

The plan keeps source, prop and generated-scene identities, but
`external_media_captured: false` is deliberate: font, image, video, audio and
any analysis input remain external files after planning. Analysis hashes identify
the captured WAVs used by that planning operation but do not retain them in the
published plan; other media are not hashed there. The plan does not prevent
later edits to media. Preserve the source documents, component
files, media and licenses for reproducibility; use the existing
[declared-input packaging workflow](DECLARED_PACKAGE.md) where applicable and
check its own inclusion limits. No render quality, runtime correctness,
cross-platform equivalence or full framework parity is claimed.
