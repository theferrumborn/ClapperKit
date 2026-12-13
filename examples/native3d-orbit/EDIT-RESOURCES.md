# Edit native 3D resources from the CLI

These requests add a small amber sphere to the existing 320×180 technical orbit
study, then remove its object, mesh and material. They demonstrate editable scene
resources, not production-resolution quality or image texturing. They require an
`rve` binary built from a revision that includes `add_native_*` and
`remove_native_*` scene edits; older binaries reject these operation types.

From the repository root, create a fresh SSD-local working directory. The
source project uses the current scene format. Edit outputs are new sibling
files, so choose fresh names on another run.

```sh
mkdir -p artifacts/native3d-edit-example
cp examples/native3d-orbit/scene.json artifacts/native3d-edit-example/source.json
rve edit artifacts/native3d-edit-example/source.json \
  --ops examples/native3d-orbit/edit-add-satellite.json \
  --output artifacts/native3d-edit-example/with-satellite.json
rve validate artifacts/native3d-edit-example/with-satellite.json
rve preview artifacts/native3d-edit-example/source.json \
  --frame 0 --backend cpu --no-cache \
  --output artifacts/native3d-edit-example/before.png
rve preview artifacts/native3d-edit-example/with-satellite.json \
  --frame 0 --backend cpu --no-cache \
  --output artifacts/native3d-edit-example/after.png
rve edit artifacts/native3d-edit-example/with-satellite.json \
  --ops examples/native3d-orbit/edit-remove-satellite.json \
  --output artifacts/native3d-edit-example/removed.json
rve validate artifacts/native3d-edit-example/removed.json
```

The layer ID is `native-geometry`; the three `edit-satellite-*` IDs are new.
Replace the full mesh, material and object values in the request to create a
different object. The object refers to the mesh and material by ID. Edits are
ordered and the final candidate must pass reference, scene-version and resource
validation. The scene itself remains editable JSON; no Rust source modification
is needed. Requests retain the existing 1 MiB and 128-operation bounds.

The two previews are low-resolution technical checks. For a visual-quality
assessment use representative frames at a minimum native and output resolution
of 1920×1080, inspect framing and motion, and obtain the user's approval. These
commands produce still images only and do not start a video export.
