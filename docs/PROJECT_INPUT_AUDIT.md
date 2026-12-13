# Audit project input snapshots

An agent can list declared input dependencies before editing or moving a project:

```sh
rve project inputs ./my-project/scene.json
```

This read-only audit opens the existing project through its normal validation and snapshot pipeline, then prints JSON. It creates no video, leaves scene and source files unchanged, and does not reopen inputs to calculate the report. Normal project loading may create its bounded temporary audio snapshots and reserved `.rve` workspace directory.

`format_version: 1` identifies the report schema. `inputs` is sorted by `role` then `id`. Each record contains a project-relative `path` and `blake3`, the BLAKE3 digest of the exact captured file bytes. Pass `--sizes` to add a `bytes` field containing each captured input’s byte length; the default report remains unchanged for strict JSON consumers. Sizes come from the same captured snapshots as the digests, without reopening source paths. Roles are `font`, `visual`, and `audio`; the identity is the pair `(role, id)`, because different roles may reuse an ID. All declared inputs appear, including declarations unused by layers or tracks. Multiple declarations referencing one path remain separate records.

`content_hash` retains the engine's existing project-content identity. It is **not** a SHA digest or a digest of the raw JSON scene file: it includes the parsed project representation and captured dependencies according to the existing engine policy. Input digests are BLAKE3 file-byte digests, not decoded-pixel or decoded-sample equivalence checks.

This is a snapshot audit, not a complete portable package manifest. It excludes managed recipe sources, linked-item extras, license/provenance files, and installed trusted code. It does not establish that a project can be copied or rebuilt from these listed paths alone. It does not validate rendering quality, authorize replacing existing files, or guarantee unchanged source files after the capture. Subsequent invocations and renders capture their own inputs; edits must continue using the engine's existing revision/conflict checks.

Missing or invalid required input snapshots cause the command to fail through normal project loading. Existing `rve inspect` output and the project schema remain unchanged.
