# EffectCraft attribution

`tools/motion/src/lib.rs` accepts alpha-last `#RRGGBBAA` color tokens using the
approach in `Rgba::from_hex` from [EffectCraft](https://github.com/storytold/effectcraft),
revision `d6c9ad664342c19e1ed473b4356292647117be62`, `crates/color/src/lib.rs`.
This is a narrow authoring integration, not a port of EffectCraft's renderer.
The SMPTE drop-frame conversion in `tools/compose/src/timecode.rs` is also
adapted from `crates/time/src/lib.rs` at the same revision. The CLI exposes it
with `rve timecode --frame 1800 --fps-numerator 30000 --fps-denominator 1001
--drop-frame` and accepts `--label '00:01:00;02'` for the inverse operation.
Only nonnegative frames and strict four-field labels are accepted. Drop-frame
is limited to 29.97, 59.94 and 119.88 exact rational rates; unsupported rates
and skipped labels are rejected. This does not modify the scene timebase or
claim an EffectCraft project-format import. It has not been built or tested.
EffectCraft offers MIT or Apache-2.0; this adaptation uses its MIT option:

Copyright (c) 2026 ArtCraft Team and the EffectCraft contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
# HSL authoring colors

The motion CLI's `hsl(h,s,l)` and `hsla(h,s,l,a)` conversion adapts
`hsl_to_rgb` in EffectCraft `crates/color/src/lib.rs` at revision
`d6c9ad664342c19e1ed473b4356292647117be62`. Hue is measured in turns and
wraps; saturation, lightness and alpha are in `0..=1`. The resulting RGB
channels follow the existing motion color contract, with no added color-space
conversion. The frozen agent authoring entry point rejects these new tokens.
Verification evidence is recorded in [FIVE_FRAMEWORK_SCOPE.md](FIVE_FRAMEWORK_SCOPE.md).

