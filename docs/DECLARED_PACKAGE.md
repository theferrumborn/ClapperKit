# Declared-input package (experimental)

The CLI can capture the scene bytes and its declared font, visual and audio
inputs into a versioned `RVEDECL` file, and check the package's structure and payload
hashes without extraction:

```sh
rve project package-declared my-project/scene.json --output project.rvepack --max-bytes 1073741824
rve project package-declared my-project/scene.json --output project-with-license.rvepack --max-bytes 1073741824 --extra assets/fonts/OFL.txt --max-extra-bytes 1048576
rve project package-declared my-project/scene.json --output managed.rvepack --max-bytes 1073741824 --include-managed --max-managed-bytes 16777216
rve project verify-declared project.rvepack --max-bytes 1073741824
```

Restore on macOS or Linux only.

```sh macos linux
rve project restore-declared project.rvepack --output restored-project --max-bytes 1073741824
```

The byte limit is the encoded package size, not a bound on all temporary disk
or memory use. Output must not exist; the output parent must exist and be
trusted against concurrent changes by the same user. On failure before
publication the private staging area is cleaned on a best-effort basis.
Signals are checked cooperatively and cannot interrupt every blocking call.

With no `--extra`, the writer uses the existing `RVEDECL1` format. Repeat
`--extra` for explicitly selected project-relative files to use `RVEDECL2`;
`--max-extra-bytes` limits both each extra and their combined payload. Extra
capture rejects symlinks and is unavailable on non-Unix targets. Verify and
restore recognize both versions.

For declared inputs, Unix packaging checks the captured bytes against a second
descriptor-anchored read and rejects files with multiple hard links, including
legitimate ones. This adds input I/O. On non-Unix systems, packaging a scene
with declared inputs currently fails closed; it is not a supported portable
workflow there. These checks do not provide an atomic file-version snapshot or
protection against every same-user directory mutation.

`--include-managed` selects `RVEDECL3`, which also captures and verifies
referenced managed recipe sources under an explicit aggregate byte budget. It
can be combined with explicitly selected extras. Verify and restore recognize
all three versions. This does not automatically include arbitrary related files.

This is not a complete project backup: unselected extras, licensing and trusted
code are not inferred. Files are captured
sequentially, not atomically as a group. Verification checks the manifest,
scene declarations, lengths and payload digests; it neither authenticates the
producer nor verifies asset decoding, and it does not extract or restore the
project. Experimental restore is available on macOS and Linux only and admits
Unicode paths within a restricted component profile. It rejects ASCII case
aliases and detects additional collisions against the target filesystem. It
does not guarantee that those paths remain distinct after moving to another
filesystem. It requires a trusted output parent and a new destination; a
crash may leave a private staging directory. Linux compilation was checked,
but Linux runtime behavior was not. Neither a successful verification nor a
digest is a signature. See the writer evidence,
verification evidence,
and Unicode restore evidence.
