# Bounded static SVG import

`rve-graphics` provides a reusable **CPU static SVG importer/rasterizer**. Scene v1 continues to reject SVG content; scene v2 integration is a separate renderer/project acceptance gate. The SVG importer does not implement animated SVG, browser behavior, SVG text shaping or embedded image decoding. The crate's separate [bounded PNG and project-file APIs](IMAGE_ASSETS.md) do not relax these SVG restrictions.

The selected implementation is resvg/usvg **0.49.0**, `default-features = false`, with svgtypes **0.16.1** (`std` only) for explicit geometry validation. The published crate manifests and the actual `Options`, `Tree::from_xmltree`, image-resolver and `resvg::render` source were inspected before implementation. `resvg` reexports the matching usvg, tiny-skia and roxmltree types. No second shaping stack is introduced.

## Public API

```rust
// All inputs are bytes and explicit dimensions; the importer receives no path or network client.
pub fn rasterize_svg(
    data: &[u8],
    width: u32,
    height: u32,
    limits: &SvgLimits,
) -> Result<RasterImage, SvgError>;

// RasterImage owns width, height and straight-alpha encoded-sRGB RGBA8 bytes.
```

[`crates/graphics/src/lib.rs`](../crates/graphics/src/lib.rs) defines `SvgLimits`, `RasterImage` and typed `SvgError::{Limit, Unsupported, Invalid, Allocation}`. Caller-provided limits are explicit; there is no duration or model/API dependency. Output fits the SVG intrinsic aspect ratio into the requested canvas, centers it, and leaves any letterbox region transparent. The SVG's own viewBox/preserveAspectRatio handling remains usvg's responsibility before this outer fit.

## Supported subset

The XML preflight allows the SVG namespace (or an unqualified SVG document) and these static elements: `svg` at the root, `g`, `defs`, `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `path`, `linearGradient`, `radialGradient`, `stop`, `clipPath`, `title`, and `desc`. Common geometry, transform, paint, stroke, opacity, gradient and clipping presentation attributes are allowlisted in the source. Unknown elements/attributes return an error rather than disappearing silently.

Solid paints, paths, simple strokes, local linear/radial gradients and simple local clip paths are supported. Local `url(#id)` paint/clip references must resolve to the correct resource type. Local gradient inheritance through `href`/`xlink:href` is permitted with duplicate-ID, missing-reference, cycle and reference-depth checks. IDs use 1–128 ASCII letters/digits/underscore/dot/hyphen. Nested clip references are rejected. `<use>`, patterns and masks are currently rejected rather than accepting potentially recursive expansion or additional unbudgeted surfaces.

Malformed path data, nonfinite/oversized coordinates, negative dimensions, malformed point lists, invalid paint/transform syntax and excessive expanded path segments are rejected before usvg conversion. This is a deliberately restricted static importer, not exhaustive SVG conformance validation; supported-attribute parsing/normalization follows the pinned Rust libraries.

## Rejected operations and external access

The following fail explicitly: SVGZ/GZip, DTD/entity declarations, XML processing instructions, foreign namespaces, scripts/event-handler attributes, `foreignObject`, `style` elements/attributes, CSS stylesheets/imports, every animation element including `animate`, `animateTransform`, `animateMotion` and `set`, text/tspan, images (including SVG data images), filters/filter attributes, patterns/masks/use, and nested SVG viewports.

Only literal local fragment references are accepted. HTTP(S), file URLs, relative/absolute external paths, traversal, data URLs, CSS escape syntax and unresolved/wrong-kind local resources fail preflight. SVG input is parsed once by roxmltree with `allow_dtd = false`, `entity_resolver = None`, and an explicit node limit, then passed directly to `usvg::Tree::from_xmltree`. This avoids usvg's convenience `from_str` path, whose inspected source enables DTD parsing.

`resources_dir` is absent and **both** usvg image resolver closures always return `None` as a second barrier. A missing resources directory alone would not prevent the default resolver from reading paths relative to the current working directory. Disabling resvg's raster codec features alone also would not exclude nested SVG images; the independent `<image>` rejection is necessary. The SVG parser/rasterizer itself has no filesystem/network/subprocess API. Separate project-file helpers read caller-selected, bounded files before their immutable bytes reach this parser; the SVG cannot trigger those helpers. The diagnostic example writes an explicitly supplied PNG path.

SVG text requires a future adapter using the existing COSMIC Text stack and project-controlled font bytes. It must not be enabled by turning on usvg's separate `text` or system-font features. Animated SVG requires explicit engine timeline semantics; static SVG import is not animation support.

## Resource and surface bounds

| Default budget | Value |
|---|---|
| Input UTF-8 bytes | 4,194,304 |
| XML nodes (including parser bookkeeping/text nodes) | 10,000 |
| XML/reference depth | 64 |
| Output pixels | 16,777,216 |
| Maximum output width/height | 16,384 each (hard library bound) |
| Per-attribute UTF-8 bytes | 262,144 |
| Aggregate explicit/implicit path and point segments | 100,000 |
| Aggregate output/intermediate surface estimate | 67,108,864 pixel-equivalents |
| Geometry/transform scalar magnitude | 1e9; finite input and accumulated transforms required |

The parser node cap applies during XML allocation; depth and content checks run before recursive usvg conversion. The separate path budget includes implicit repeated path commands and polygon/polyline points. Byte/node/path/depth limits bound parsing work; they are not a measured whole-process RAM ceiling or an adversarial timing guarantee.

Filters, masks, patterns, nested viewports, recursive use and nested clipping are rejected initially. After conversion, the importer walks the actual usvg group tree and accounts for the output plus each isolated group surface using transformed layer bounds and a four-pixel antialiasing halo. A clipped group conservatively reserves a layer and two clip-mask surfaces. The sum, rather than only the largest individual allocation, must fit `max_surface_pixels`; these surfaces use RGBA bytes in resvg, so pixel-equivalents conservatively count masks as full RGBA surfaces. Geometry trees and allocator overhead are additional memory.

Rotation, shear or reflection of an isolated opacity/clip group is explicitly unsupported until its offscreen allocation bounds are separately proved. Ordinary nonisolated path transforms remain supported. Extremely large isolated bounds fail rather than relying on upstream best-effort allocation/clipping. Surface estimates are conservative and may reject a document that would render with less memory.

## Color and alpha contract

resvg's documented output is encoded sRGB in tiny-skia premultiplied RGBA8. `rasterize_svg` unpremultiplies those **encoded** channels with integer rounding; alpha-zero output RGB is set to zero. Unpremultiplying after applying an sRGB transfer would give incorrect colors. At partial alpha, 8-bit premultiplication has already lost precision, so a recovered channel can differ by one or more codes at low alpha.

The public result is **straight** encoded sRGB, matching a future image-asset boundary. A scene compositor must then decode sRGB and premultiply in linear light before engine blending. This contract does not make resvg's internal SVG group compositing a new linear-light scene effect pipeline, and no GPU/CPU image equality claim follows from this standalone importer.

## Reproducible evidence

```sh
cd .
./cargo test -p rve-graphics
./cargo clippy -p rve-graphics --all-targets -- -D warnings
./cargo run -p rve-graphics --example svg -- artifacts/vector-original.png
./cargo tree -p rve-graphics -e features
```

Earlier validation details identify the source and measurement scope.

Named tests in the source cover exact simple-path/rectangle pixel goldens, encoded-space alpha recovery and transparent zeros, gradient endpoints, clip inclusion/exclusion, aspect-preserving letterboxing, repeatable original-fixture output, malformed XML/UTF-8/geometry, DTD/entities/processing instructions, external file/HTTP/data/traversal references, CSS escapes, forbidden script/animation/text/image/filter operations, wrong/missing/cyclic/deep references, input/node/depth/pixel/attribute/path/surface budgets, and extreme dimensions. These are numeric golden-style checks, not a broad perceptual SVG regression suite.

Actual resolved resvg/usvg feature sets are empty: SVGZ, text, system fonts, memmap fonts, raster-image decoders and usvg writer remain disabled. Their required pure-Rust parsing/helper dependencies still exist; for example `imagesize` and `data-url` in a Cargo graph are not proof that this API accepts images. tiny-skia's Rust PNG/std/SIMD features are present. No native codec implementation or browser runtime is introduced by this selection. A complete production-graph audit must be refreshed when scene/CLI integration adds the graphics crate to that graph; the standalone library's current graph is a separate scope.

Scene/schema integration, content-addressed SVG assets, SVG image-layer composition in linear light, GPU texture upload/reuse, broader SVG compatibility, animation and text adapters remain open work. No Phase 2 completion claim is made by this library alone.
