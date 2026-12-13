# Local hound 3.5.1 RIFF framing patch

`vendor/hound` is copied from the locally cached crates.io hound 3.5.1 source
(crate checksum `62adaabb884c94955b19907d60019f4e145d091c75345379e70d1ee696f7854f`,
upstream commit `2cddb275183a6146c0dff2c758ff936d00147af1`). The original
`src/read.rs` SHA-256 is
`4ee18005e5da74b36bc5832917e9ea21e2321c55d9525dab4534124579b84481`.
The upstream Apache-2.0 license is retained in `hound/license`.

The local reader patch consumes the entire declared `fact` payload, skips RIFF
padding after odd-sized non-data chunks, reads extended WAVEFORMATEXTENSIBLE
format payloads without interpreting their extra bytes as chunk headers, and
rejects channel block alignment that is zero or not divisible by channel count.
`crates/audio/tests/hound_riff_framing.rs` directly exercises the patched reader;
the engine's additional RIFF extent checks remain separate. The patch does not
claim that arbitrary malformed media is safe or that every WAV flavor is
supported. Six trailing-whitespace-only lines in `src/lib.rs` were also
normalized; this does not change behavior.

Moving this older edition-2015 crate from the registry to a local path exposes
120 existing compiler warnings: 115 `try!` deprecations, one deprecated
`Error::description`, one anonymous parameter, one bare trait object, one unused
method and one unnecessary transmute. These are retained visibly rather than
blanket-suppressed; the engine's decoder-enabled library Clippy with warnings
denied passed while Cargo reported the dependency warnings separately.
