# Static PNG and SVG fit placement

`fit-image-box` places a static PNG or indexed PNG image in a local rectangle
using the captured source dimensions. Aspect-preserving modes keep the source
ratio; `fill` explicitly stretches. It ignores the possibly stretched width and
height already authored on the layer. The complete
captured PNG is validated, and the receipt reports its dimensions and BLAKE3.
The command keeps the result beside the source scene and refuses existing output.

```sh
rve fit-image-box scene.json --layer photo --x 80 --y 100 --width 960 --height 540 --output fitted.json
```

Horizontal and vertical alignment default to `center`; each can be `start`,
`center`, or `end` via `--horizontal-align` and `--vertical-align`.
`--fit` selects `contain` (default), `cover`, `fill`, `none`, or
`scale-down`. `contain` preserves aspect inside the box; `cover` preserves
aspect while filling the box; `fill` stretches; `none` keeps source dimensions;
`scale-down` chooses the smaller of `none` and `contain`. Overflowing artwork
receives an owner-local rectangular mask, so the visible result is clipped to
the box. Alignment also applies when artwork overflows. The `fitted_rectangle`
receipt describes the full artwork before clipping.

```sh
rve fit-image-box scene.json --layer photo --x 80 --y 100 --width 960 --height 540 --fit cover --output covered.json
```

`--composition id` edits a shared definition in its own local canvas coordinates,
affecting every instance. Root-space bounds through caller transforms require
separate checks.

The Rust API is `image_box::prepare_static_image_box_for_owner`. It uses the
project's immutable asset snapshot even if the original file later changes.
CLI publication additionally validates the serialized scene and current inputs.
The saved scene still refers to ordinary asset paths: future replacements can
change its source aspect. The receipt identifies the captured bytes used by the
placement operation.

The layer must be unscaled and static, without animation, projection, masks,
effects or other paint modifiers. Recipe ownership must first be detached.
Indexed images retain their palette binding and any palette cycle; their geometry
must still be static. An override palette must cover every captured source index,
and an embedded palette must contain every entry referenced by its cycle.
SVG uses the separate `fit-svg-box` command with the same fit choices. The new
`prepare_static_image_box_for_owner_with_fit` and
`prepare_static_svg_box_for_owner_with_fit` Rust APIs accept `ImageFit`; the
original APIs retain `contain`. An overflow mask makes a subsequent fit fail
the pre-existing no-mask admission check; remove or edit the mask explicitly
before refitting. Animated geometry fitting is not implemented. This static
operation is not yet connected to motion composition image variables. A fitted image rectangle does not certify visual quality or
the composition's overall design.
The [indexed placement example](../examples/indexed-image-box/README.md) provides
an original indexed PNG and a cycling embedded palette. The real CLI example
and both source-dependent rejection cases were run against a local debug build;
the scoped evidence
records input hashes and CPU previews. The final-source CLI image-box suite
passed four tests and the project suite passed nine. These checks cover the
selected fixtures, not all indexed images or cross-device rendering.

The `fit-svg-box` command and Rust API `image_box::prepare_static_svg_box_for_owner`
also fit ordinary static SVG image layers. The command accepts the same box,
alignment and optional composition arguments as `fit-image-box`:

```sh
rve fit-svg-box scene.json --layer artwork --x 80 --y 100 --width 960 --height 540 --output fitted-svg.json
```

Its `source_viewport` receipt uses floating
dimensions so fractional SVG viewport sizes are preserved. The viewport comes
from the isolated, validated usvg tree used by the renderer; percentage and
default root dimensions follow that parser's existing policy. This sizes the
root viewport, rather than the painted artwork bounds or an arbitrary viewBox
reinterpretation. External resources, scripts and unsupported SVG operations
remain rejected. The existing PNG API and CLI receipt keep integer
`source_size`; the SVG API has a distinct result type.
An editable [fractional-viewport example](../examples/svg-box/README.md) includes
the scene and source SVG; its exact files await CLI execution.

Targeted project tests cover actual CPU pixels, captured bytes after source-file
removal, and two instances of a shared definition. The real CLI test covers
source aspect, publication, no-clobber and rejection without partial output.
The PNG and SVG project tests and both CLI tests passed; focused Clippy passed.
No video was produced. Logs include `artifacts/svg-box-cli-dec02.log` and
`artifacts/svg-box-cli-clippy-dec02.log`.

The SVG API extension passed all five project image-box tests, including the
three existing PNG regressions. New checks cover a fractional root viewport,
actual CPU paint using a captured source after file removal, percentage and
default root sizing through the admitted parser, and rejection of malformed,
scripted and external-image SVG sources. Graphics/project library Clippy also
passed. Logs: `artifacts/image-box-svg-tests-final.log` and
`artifacts/image-box-svg-clippy-final.log`. An earlier test used PNG content
with an SVG asset and failed admission; the final helper and fixtures use
the distinct SVG scene content type.

```sh
./cargo test -p rve-project --test image_box --locked --offline -j 1
./cargo test -p rve-cli --test image_box --locked --offline -j 1
./cargo clippy -p rve-project -p rve-cli --lib --bin rve --locked --offline -j 1 -- -D warnings
```
