# Authored cue text and karaoke spans

`apply-karaoke-cues` replaces one unowned root text layer's text and karaoke
bindings from an inclusive range of the scene's explicitly authored root word
cues. It preserves each cue's UTF-8 bytes and sample timestamps. The caller
chooses the separator; it lies outside every binding. This can be a space for
word separation or a hard line break between cues. The command does not infer
speech, words, beat positions or lyric timing.

For individual line breaks, use version 2 with the same fields and add, for
example, `"line_break_after": [1, 4]`. Each number is an absolute root cue
index. The selected gaps become one newline instead of the separator; other
gaps keep the separator. Indices must be strictly increasing, unique and lie
between `first_cue` and the cue immediately before `last_cue`. A break does not
change cue timestamps, cue indices or the text inside any binding. This is
explicit layout; it does not automatically fit text or select line breaks.

Create a version 1 JSON script:

```json
{
  "version": 1,
  "layer_id": "lyric",
  "first_cue": 0,
  "last_cue": 1,
  "separator": " ",
  "mode": "step",
  "before_color": [0, 0, 1, 1],
  "active_color": [1, 0, 0, 1],
  "after_color": [0, 1, 0, 1]
}
```

Use a new output beside the source so relative asset paths retain their meaning:

```sh
rve apply-karaoke-cues project/scene.json --script cues.json --output project/karaoke.json
rve preview project/karaoke.json --frame 2 --output project/frame.png
```

The Rust entry point is `rve_project::karaoke_cues::prepare_karaoke_cues` with a
captured `Project` and `KaraokeCueScript`. It returns a private edited scene and
the generated `WordBinding` list; the source project is not mutated. Existing
text size, font, position and other layer attributes are retained. Fit or lay out
the new text separately when its changed length requires it.
For geometry-static root karaoke text, `fit-text-box` can publish a fitted
scene while preserving cue bindings. It rechecks shaping after changing size
and wrapping; see [the fit contract](TEXT_INK_FIT.md) for its limits.
The version 2 Rust entry point is `prepare_karaoke_cue_layout` with a
`KaraokeCueLayoutScript`; the version 1 type and behavior are unchanged.

The script accepts at most 16 separator bytes and at most 100,000 selected
bindings. Combined generated text is bounded to 1 MiB before allocation; final
scene admission may impose a stricter cumulative text limit. Cues must fit the
scene's existing audio contract. Bindings are checked against actual captured
font shaping, including whole-cluster boundaries. Joining two cues with an empty
separator can create one ligature or combining cluster; such split bindings are
rejected. Cue text containing a hard line ending is not a valid single binding.

The target must be a root text layer in a scene without recipe ownership. Detach
managed ownership explicitly before editing. The generated karaoke clock stays
`root_audio_word_cues`; this interface does not remap cues into nested owner
clocks. Renderer timing keeps the existing rational frame-start/sample-clock
semantics, so a short cue can fall entirely between visible frames. Layer windows
and other paint modifiers can hide the text. No first-visible-pixel or listening
quality guarantee is implied.

Karaoke requires a supporting scene version. Existing scene serialization
readback checks are preserved; migrate older documents explicitly when a legacy
numeric representation cannot be republished exactly. Output publication is
exclusive and occurs after scene, captured-font and serialization validation;
errors do not create a partial output or overwrite an existing file.

The focused tests cover multibyte Turkish, combining marks, Arabic fallback,
30000/1001 fps with 48 kHz cues, real CPU frame changes, missing source fonts
after capture, a split combining cluster, bounds/ownership rejection and actual
CLI no-clobber behavior. They do not establish all-script shaping conformance,
GPU parity, inferred timing or human readability.
