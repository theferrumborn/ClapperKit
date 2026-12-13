# Bounded PNG and project-file assets

`rve-graphics` provides byte-only PNG/SVG rasterizers and explicit project-file read helpers. Rendering, cache hashing and job snapshots must consume the **same captured bytes**. These functions do not load a model, contact a network, run shell commands or dispatch an external codec. Scene v2 integration follows ADR 0007; actual renderer/export integration has separate tests and is not established by this library alone.

## Public Rust boundary

```rust
// Pixel parsers consume immutable caller-provided bytes, never paths or URLs.
pub fn rasterize_png(data: &[u8], limits: &PngLimits) -> Result<RasterImage, AssetError>;
pub fn resolve_project_asset(root: &Path, relative: &Path) -> Result<PathBuf, AssetError>;
pub fn open_project_asset(root: &Path, relative: &Path) -> Result<std::fs::File, AssetError>;
pub fn read_project_asset(root: &Path, relative: &Path, limit: u64) -> Result<Vec<u8>, AssetError>;

// Existing rasterize_svg and RasterImage remain shared across CPU/GPU adapters.
// RasterImage { width: u32, height: u32, rgba: Vec<u8> } stores straight encoded-sRGB RGBA8.
```

The crate also exports `MAX_SVG_INPUT_BYTES = 4 MiB` and `MAX_PNG_INPUT_BYTES = 32 MiB`. `AssetError` distinguishes `Limit(String)`, `Unsupported(String)`, `Invalid(String)`, `Io(std::io::Error)` and `Allocation`. SVG retains its existing `SvgError` type. Allocation errors use fallible reservations for owned byte/output vectors; upstream library allocations remain subject to the limitations below.

`PngLimits` defaults:

| Field | Default / meaning |
|---|---|
| `max_input_bytes: usize` | 33,554,432; complete encoded file |
| `max_pixels: u64` | 16,777,216; checked nonzero width × height |
| `max_output_bytes: usize` | 67,108,864; final RGBA8 and expanded decoder output individually |
| `max_metadata_bytes: usize` | 1,048,576; aggregate non-IDAT chunk framing/payload |
| `max_decoder_bytes: usize` | 67,108,864; PNG decoder's explicit best-effort internal allocation budget; at least 128 KiB is required for validation scratch |
| `max_allocation_bytes: usize` | 201,326,592; conservative reservation model: decoder budget + worst-case expanded pixels + final RGBA output |

The project layer additionally enforces aggregate scene bytes (128 MiB in ADR 0007), asset count and kind-specific input limits. Stateless rasterizers cannot infer aggregate memory for other assets, immutable snapshots, renderer caches, fonts or GPU textures. Callers must budget those separately. Input bytes already owned by the caller and Rust allocator overhead are not part of the decoder's modeled-allocation figure; it is not a measured process RSS ceiling.

## Supported PNG subset and color contract

Supported: 8-bit RGB, RGBA, grayscale and grayscale-alpha; 1/2/4/8-bit palette and grayscale expanded to 8-bit output; palette/RGB/grayscale `tRNS`; static Adam7 interlace; consecutive split IDAT chunks. No 16-bit input is silently stripped or quantized: it fails explicitly.

Untagged files are **assumed encoded sRGB by this API contract**. An `sRGB` chunk with a standard rendering intent is accepted. Legacy `gAMA=45455` and the exact standard sRGB `cHRM` coordinates are accepted as the sRGB convention; other gamma/chromaticity declarations fail. All ICC profiles, including profiles that might describe sRGB, are rejected because no ICC transform is implemented. cICP, mastering-display/content-light HDR chunks, EXIF and unknown chunks are rejected explicitly; wide-gamut/HDR pixels are never relabeled as sRGB. ICC identification/conversion, Display P3 and 16-bit precision require a future explicit API and tests.

Pixels leave PNG decoding in **straight-alpha encoded sRGB**. Partially transparent RGB codes remain unchanged; hidden RGB is set to zero only where alpha is zero. There is no background flattening, gamma transform or encoded-space premultiplication. A scene compositor decodes sRGB first, then premultiplies/blends in linear light. PNG decoding and the [SVG boundary](SVG.md#color-and-alpha-contract) produce the same outer representation, but resvg's internal encoded-space group compositing and unpremultiplication precision remain distinct limitations.

APNG control/frame/data chunks (`acTL`, `fcTL`, `fdAT`) are rejected anywhere in the file. The API does not silently render an animation's first frame. Plain bounded text/density/time/background/significant-bit metadata may be ignored for pixel interpretation. Compressed/international text (`zTXt`/`iTXt`) is initially rejected rather than permitting metadata decompression bombs or silently accepting malformed compressed metadata. Unsupported operations return typed errors.

## Integrity, decompression and allocation bounds

Before constructing a decoder, preflight checks the complete signature/chunk layout, first/unique IHDR, lengths/reserved bits, **every chunk CRC**, no trailing bytes after IEND, supported bit-depth/color/profile metadata, consecutive IDAT, metadata/pixel/output/allocation budgets, and a 65,536-chunk structural cap. IHDR multiplication/allocation sizes use checked arithmetic. Malformed, missing, duplicate and unsupported structure fails before pixel allocation where possible.

`PLTE` must contain 1–256 complete RGB entries: 3–768 bytes with length divisible by three. This local check rejects malformed four/five-byte palettes before the pinned decoder's expansion can panic. The captured regression records original valid-CRC/zlib fixtures, structured post-fix errors and byte-identical valid previews. The graphics package passes 31 tests, including 24 malformed/valid palette cases, and two image-path renderer tests pass with actual Metal coverage.

PNG payload decoding occurs when the image is consumed. CLI `validate` checks the scene and asset references without certifying decoded PNG pixels; the captured probe reports those successful validation results separately from preview decoding. Intentional-empty and clipped content retain their existing decode gates.

The inflater first streams IDAT payload slices without concatenating them into a second encoded-image allocation. It validates the exact expected filtered scanline byte count, including Adam7 pass geometry, with at most one byte of overrun accepted for detection. A tiny IHDR accompanied by a much larger deflate output therefore fails after the declared scanline budget rather than decoding the entire bomb. A fixed 16 KiB scratch buffer is used. The final PNG decoder then performs its own strict checksum/pixel decode and reads to finalization. This intentionally performs decompression twice for bounded input validation; assets are expected to be decoded once per immutable snapshot/cache entry, not every frame.

`png::Limits` explicitly documents a **best-effort** internal allocation limit and excludes caller-owned output buffers. The wrapper separately checks its output buffers and conservative allocation model before reservation, rejects profile/compressed metadata amplification paths, and bounds decompressed image work. These checks are not a formal proof of the allocator's global peak memory or every upstream implementation detail. A library update requires rechecking this source-level contract. Extremely small internal budgets fail before inflater construction.

## File paths and snapshot lifetime

`resolve_project_asset` requires a UTF-8, component-normal, project-relative path. Empty/dot/parent segments, absolute/prefix paths, backslashes, colon/URL/drive syntax and NULs are rejected before filesystem access. The root and destination are canonicalized; destination containment uses path components, and the target must be a regular file. A symlink resolving outside the root fails; one resolving to an internal regular file is accepted.

`open_project_asset` returns a checked regular-file handle. On Unix it pins the canonical root directory, resolves existing internal symlinks to a contained relative target, and traverses that target using descriptor-relative `openat` with `O_NOFOLLOW` at every component. Intermediate components require directories; the final open is nonblocking so a raced FIFO cannot wait for a writer before the type check. Replacing a resolved leaf or parent with a symlink is rejected. Replacing the root's path name after it was opened does not retarget the pinned grant. This uses the already-resolved `nix 0.31.3` package and adds no new locked package version.

`read_project_asset` uses that handle, checks its byte length, and caps all reads from the **same opened file** at `limit + 1` to detect growth. The disk-backed audio snapshot loader also uses `open_project_asset`. Returned owned bytes are an immutable snapshot once placed in the renderer's `Arc<[u8]>` inputs. Do not hash a path and then reread it later during rendering; hash the bytes passed to the renderer.

The initial root grant remains an ambient path open. Apple directory handles use `O_SEARCH`, and Linux/Android use `O_PATH`, preserving access to known readable assets through search-only directories. Other Unix targets retain read-only directory handles and their additional read-permission requirement; see the permission follow-up. Concurrent directory reparenting and in-place file writes are not a race-free containment or immutable-source guarantee. The final regular-file check happens after open: `O_NONBLOCK` prevents the selected FIFO wait, but does not guarantee every device's open is nonblocking or side-effect-free. `O_NOCTTY` prevents acquiring a substituted terminal as the controlling terminal. The non-Unix implementation still resolves and opens by path, and has the earlier component-replacement window. `resolve_project_asset` itself returns a path without pinning it; callers that later open that path do not receive this Unix protection. Font loading that uses the byte reader receives the same scoped traversal; independent font-path APIs have not been certified by these tests. Hard-linked files inside a project are not a provenance proof. No SVG/XML reference can call this filesystem helper: both SVG image resolvers remain disabled independently. See the scoped traversal evidence.

## Executed checks and dependency evidence

```sh
./cargo test --locked -p rve-graphics
./cargo clippy --locked -p rve-graphics --all-targets -- -D warnings
./cargo tree --locked -p rve-graphics --target aarch64-apple-darwin \
  -e normal,build --prefix none --format '{p}|{f}'
```

Earlier validation details identify the source and measurement scope.

The production implementation uses `png 0.18.1` with defaults off, `crc32fast 1.5.3` (`std`) and `flate2 1.1.10` (defaults off, `rust_backend`). These were already resolved Rust packages. The actual graphics graph selects `miniz_oxide` for deflate and does not select zlib-rs, libz, FFmpeg or another native codec. `png`'s optional `zlib-rs` feature remains off. Full active feature output and executed logs are under `research/evidence/v2-asset-*`; scene/CLI/GPU integration requires a later graph and rendering test pass.

Primary references: [png Decoder 0.18.1](https://docs.rs/png/0.18.1/png/struct.Decoder.html), [published png source](https://docs.rs/crate/png/0.18.1/source/src/decoder/mod.rs), [PNG specification](https://www.w3.org/TR/png-3/). The exact published crate source was inspected for output transformations, `Limits`, checksum handling and finalization before implementation.
