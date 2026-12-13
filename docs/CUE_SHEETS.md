# Frame-based cue sheets

`rve-compose` cue sheets give motions named start frames. A cue can be an
absolute frame or a signed offset from another cue; forward references are
allowed. `CueSheet::resolve` detects missing names, cycles, invalid frame
positions and conflicting motion, and returns the resolved positions and motion
tree. `Film::with_cues` also checks the film and layer visibility windows.

`CueSheet::shifted(offset)` returns a sheet moved by a signed number of frames.
It moves absolute cue anchors and preserves relative relationships, so all
placements move together without manually rewriting their timing. The method
validates the resulting sheet, including motion end-frame overflow, before
returning it. Film and layer visibility are checked when attaching it to a film.
The sheet is consumed; clone it first if the original must be retained.
The CLI equivalent is `rve cue-shift input.json output.json --frames -30`;
it writes a new sheet without overwriting an existing file. It has not been
built or tested in this work session.

`CueSheet::renamed(old, new)` renames a cue and updates relative cue references
and motion placements together. It validates the original and result and rejects
missing, invalid or duplicate names. From the CLI, use
`rve cue-rename input.json output.json --old intro --new opening`; output is a
new file and existing files are not overwritten. This route has not been built
or tested in this work session.

```rust
use rve_compose::prelude::*;

let sheet = CueSheet {
    cues: vec![
        Cue { name: "intro".into(), position: CuePosition::Frame(30) },
        Cue { name: "title".into(), position: CuePosition::Relative {
            cue: "intro".into(), offset: 15,
        }},
    ],
    placements: vec![CuePlacement {
        cue: "title".into(),
        motion: Motion::tween("title", MotionProperty::Opacity, 0.0, 1.0, 20, Easing::Linear),
    }],
};
let shifted = sheet.shifted(60)?; // intro is at frame 90, title at 105.
# Ok::<(), String>(())
```

This is a declarative frame scheduler, not a Motion Canvas coroutine runtime.
