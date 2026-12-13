# Isolated exact JSON decoding

This is serde_json 1.0.157, copied from the locally cached crates.io package
with only the Cargo package name changed to `rve-serde-json-exact`. The library
source, build script, original license texts and upstream tests are unchanged.
The original package archive SHA-256 is
`debc07d7854b58dfc9e9b75c1ed833dbc8fa7e5a1458fc0c7e33d217567eb9cc`.

The separate package identity prevents Cargo's additive feature unification from
turning on `float_roundtrip` for the legacy parser. The Scene20 byte reader uses
this package with `float_roundtrip`; the existing serde_json package remains
unchanged for Scene1–19 and frozen source contracts. Review security advisories
and upgrade both copies together; this path package does not automatically
inherit advisory matching under the original crates.io package name.
