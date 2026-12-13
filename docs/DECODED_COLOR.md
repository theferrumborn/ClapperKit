# Decoded-color observation and explicit numerical comparisons

This page describes decoder color metadata and explicit numerical comparisons. Earlier validation details identify the source and measurement scope.

Canonical validation and the source/executable capture bind the completed component receipts and local build provenance.

## Pipeline and interpretation

The measured export pipeline is:

```mermaid
flowchart LR
    A[Renderer straight sRGB RGBA8] --> B[sRGB inverse and linear black matte]
    B --> C[BT.709 source OETF]
    C --> D[Limited YUV420 and AV1]
    D --> E[AVFoundation BGRA channel codes]
    E --> F[Unchanged raw-code measurements]
    E --> G[Explicit inverse source-OETF assumption]
    G --> H[Common linear RGB diagnostics]
```

The [media contract](MEDIA.md) defines the export conversion. The separate development verifier observes encoded track descriptions, decoded sample format descriptions and actual buffer attachments/getter as distinct provenance. Missing metadata remains missing. Track range flags do not trigger rescaling of returned RGB bytes.

On the captured Apple M4/macOS 27 path, all three 300-frame observations have one fully represented, stable metadata signature: primaries, transfer and matrix identify `ITU_R_709_2`; the actual buffer color-space attachment and getter identify `kCGColorSpaceCoreMedia709`. The report retains `decoded_rgb_transfer_verified:false`. Names and stable tags alone do not establish numerical transfer behavior or display colorimetry.

## Metadata-only validation

The isolated-probe baseline comparison preserves all 900 legacy sample rows and every other legacy report value against the earlier immutable verifier reports. Nine complete RGBA dump pairs match byte-for-byte, including checked alpha and reconstructed BGRA hashes. The integrated-verifier comparison then matches all report values, including complete metadata, for the same three movies and all nine dump pairs. Only independently validated dump destination paths are normalized. These are overlapping comparison stages, not additional distinct movie sequences.

The collector retains at most sixteen track descriptions and sixteen first-occurrence decoded signatures. Strings are admitted at a 256-UTF-16-unit limit before copying/allocation. Typed CoreFoundation checks, owned OS references and explicit missing/unexpected/incomplete/overflow states preserve bounded observation. Unnamed spaces and ICC length-only identities cannot establish exact all-frame identity. The captured probe sources and audit retain the API/dependency scope.

Native observation requires **macOS 12+** for CopyAttachment. Builds use `MACOSX_DEPLOYMENT_TARGET=12.0`. Two direct CoreFoundation/CoreGraphics edges were added to existing locked package versions; CoreVideo's binding feature also enables CGDirectDisplay, although the observer calls no display API. Current integrated-verifier checks pass 21 tests, strict all-target Clippy and workspace formatting. The earlier isolated-probe 21-test run overlaps this scope.

## Known-color chart

The native validation checks thirty opaque patches in a 512×512 ordinary Scene14 scene. Every intended center and every pixel in each 48×32 inset ROI matches its intended RGBA bytes; complete CPU and Metal images are byte-identical. Patches align to even 2×2 chroma boundaries and sampling stays away from edges.

Two silent 30-frame/30-FPS AV1 movies use speed 10, two threads, 30-frame fragments and quantizers 120/40. All sixty frames fully decode with exact PTS and one-second container durations. Individual OS sample durations remain invalid/null. The decoded analysis independently reads **frame 0 only** from each movie, with actual raw payload/hash/opaque-alpha checks. Each setting measures 138,240 RGB samples across the thirty interiors.

| Conditional reference | q120 MAE / maximum code error | q040 MAE / maximum code error |
| --- | ---: | ---: |
| Original sRGB stored codes | 8.2689163773 / 19 | 8.2667245370 / 17 |
| Ideal retained BT.709 source-OETF codes | 0.4311847979 / 3.2441427754 | 0.4217852252 / 3 |
| Rounded-f64-YUV inverse, retained BT.709 codes | 0.1662254051 / 3 | 0.1556134259 / 3 |

The aggregate preserves exact values and assumptions. Native gray 128 becomes uniform decoded gray 115 in both measured frame-0 ROIs, matching the rounded YUV-inverse hypothesis. The controlled measurements support a retained-BT.709 numerical interpretation on this captured path. The rounded model includes a quantization/inverse-matrix hypothesis, so its residual is not isolated codec loss.

Both authored-static movies report `has_varying_frames:true`. Stable metadata and the two frame-0 ROI measurements do not establish identical numerical colors on every reconstructed frame. This chart does not calibrate a display, establish a universal CoreMedia709 profile, identify a production converter defect or approve perceptual quality.

## All-frame follow-up

An independent temporal analysis
examines all 30 frames of each existing chart movie, with all 30 inset ROIs per
frame. PTS, opaque alpha and the dumped RGBA/BGRA hashes were checked. Across
those samples, q40 gives a conditional BT.709-source-OETF MAE of 0.421694 code
and maximum 3; q120 gives 0.433565 and 3.244143. Against stored sRGB codes the
respective MAEs are 8.266634 and 8.271726. These are conditional code-domain
measurements of two static fixtures, not proof of the decoder transfer function,
isolated codec loss, display calibration, or human visual acceptance.

An additional 420v plane observation
requested video-range bi-planar output directly from AVFoundation for both
30-frame charts. The returned format, plane dimensions, strides, PTS and hashes
were checked for every frame. Against an independent rounded f64 limited-range
BT.709 hypothesis, aggregate Y/Cb/Cr mean absolute code errors were respectively
0 / 0.000336 / 0.000084 at q40 and 0.000360 / 0.017891 / 0.000263 at q120.
This establishes properties of the returned planes for these fixtures; it does
not prove that AVFoundation performed no internal conversion or isolate codec
loss from the rest of the pipeline.

## Explicit comparator policy

The comparison tool keeps its two-path CLI and `compare_files` API on `rustvideo.frame-comparison.v1`. Actual compatibility receipts execute 36 captured-tool commands: twelve default pairs retain byte-identical pretty JSON and JSON values against the frozen v11 binary; six explicit sRGB/sRGB pairs retain default metrics; six mixed-transfer pairs retain raw-code and alpha metrics.

Any explicit transfer flag selects the separate v2 report. Each omitted side defaults to sRGB:

```sh
./artifacts/decoded-color-metadata-v1/compare-frames \
  ./artifacts/v14-glyph-observer/glyph-primary-metal/frame-000.png \
  ./artifacts/v14-encoded-metrics/glyph-primary-frame-000-decoded.png \
  --left-transfer srgb --right-transfer bt709-oetf
```

`bt709-oetf` means the inverse **source OETF**, using the 0.081 branch and 4.5/1.099/0.099/0.45 constants. It is distinct from the BT.1886 display EOTF and from applying an ICC/CoreMedia profile. The rounded continuous junction gap contains no normalized 8-bit integer code. Both inputs share assumed sRGB/BT.709 D65 primaries; alpha stays linear and inputs remain caller-declared straight alpha. The evidence here uses verified opaque SDR images. Matte metrics encode continuous sRGB after linear compositing.

Policies are caller-selected; embedded profiles and tags do not select them automatically. Raw images, channel codes and earlier measurements retain their bytes and original stated assumptions. No image retagging/remapping or encoded renderer-error threshold is applied. Seventeen comparator tests, strict Clippy and formatting pass. Primary references distinguish signal definitions from experimental decoder behavior.

## Build and acceptance scope

The integrated source capture checks 561 regular files, zero symlinks and 19,674,432 bytes with equal Unix modes before/after separate tool builds. Release identities bind the archive and executables. This is local build provenance, without a reproducible-binary attestation. The Scene14 full-workspace 715/789 results retain their earlier source scope; they are not fresh full-workspace runs for this tool checkpoint.

CI configuration now includes standalone comparator format/lint/test/release-build commands and the macOS deployment setting. Remote CI execution remains unperformed. Encoded visual quality, temporal/perceptual coverage, display calibration, external human acceptance, complete style/reference coverage and the remaining Master gates stay open.
