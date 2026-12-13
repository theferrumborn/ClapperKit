# Native string and color interpolation

The existing `rve interpolate` numeric API stays unchanged.
`rve interpolate-string` and
`rve_compose::interpolate_strings::interpolate_string` add bounded native
authoring helpers without a browser or JavaScript runtime. These are explicit
native contracts, not proof of complete Remotion/CSS compatibility.

Examples for a built CLI, from the project root:

```sh
rve interpolate-string --value 15 --input-range 0,30 --output-value 'translate(0px, 20px)' --output-value 'translate(120px, 80px)' --left clamp --right clamp
rve interpolate-string --kind color --value 15 --input-range 0,30 --output-value '#17345f' --output-value 'rgba(235, 180, 76, 0.6)' --left clamp --right clamp
rve interpolate-string --value 10 --input-range 0,20 --output-value=-40px --output-value=80px
```

Each `--output-value` is a separate argument. Commas inside `rgb()`, `rgba()`
or transform strings are preserved. Leading negative strings can use
`--output-value=-40px`. The command writes one JSON response to stdout and does not edit a scene or render media.

## Contract

- Template values require identical literal portions and units, with 1–64
  finite numeric components. Unit conversion, CSS parsing and differing
  transform structures are not inferred.
- Color values admit `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `transparent`,
  and the documented comma-separated `rgb()`/`rgba()` subset. Numeric channel
  tokens must be complete valid CSS numbers. General CSS color spaces, named
  colors, `calc()` and color profiles are not implemented here.
- Color interpolation treats encoded sRGB channels and straight alpha
  independently, clamps channels to their valid output interval, and reports
  `encoded_srgb_straight_alpha`. This is not premultiplied-linear interpolation.
- The native numeric helper controls segment selection, easing, posterization
  and clamp/wrap/extend extrapolation. String identity extrapolation is
  rejected. Authored keyframe strings are retained after the actual numeric
  component evaluation succeeds; a shortcut cannot hide numeric overflow.
- At most 256 range entries and 4096 bytes per authored value are admitted.
  Unsupported, mismatched or nonfinite values return errors.

This helper produces values for editable authoring workflows. Runtime binding
of arbitrary strings into every GUI property, full upstream API compatibility,
cross-platform numerical behavior and visual output acceptance remain open.

## Evidence

Verification records are available in the [project ledger](FIVE_FRAMEWORK_SCOPE.md) and earlier source review.