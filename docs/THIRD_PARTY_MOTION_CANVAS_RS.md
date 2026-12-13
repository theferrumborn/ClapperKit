# motion-canvas-rs attribution

The easing equations in `tools/compose/src/interpolate.rs` are adapted to
f64 from [motion-canvas-rs](https://github.com/PauloUbirajara/motion-canvas-rs)
commit `276ff552b6111921df36846d9a7866e21c111d04`, `src/core/easings.rs`.
The upstream file credits easings.net for the equations. This integration
does not include its renderer, runtime, video exporter or optional FFmpeg path.

The SDK's `Curve` now exposes cubic, quartic, quintic, sine, exponential,
circular, back, elastic and bounce easing in addition to existing curves.
Circular curves can produce a non-finite value when `Extend` evaluates them
outside their mathematical domain; the interpolation API returns an error in
that case. Trigonometric and exponential operations are not promised to be
bit-identical across platforms. These variants are also available in the
`interpolate` CLI curve selector, for example:

```sh
rve interpolate --value 0.5 --input-range 0,1 --output-range 0,100 --curve out-bounce
```

The CLI computes a number; it does not itself add an animation to a scene.
The changes have not been built or tested in this work session.

## Upstream MIT license

Copyright (c) 2026 Paulo Ubirajara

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
