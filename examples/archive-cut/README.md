# A held camera and a split sound edit

This editable 4.5-second timing study uses an envelope crossing an archive counter and a cut to its seal. The two original mono WAVs are synthetic timing cues. Replace them with recorded paper and furniture sounds for a production scene.

At 24 fps the wide shot occupies frames [0,60), the insert [60,108). While the envelope moves, the wide camera holds until frame 32. It then pans by 56 units over 16 frames, matching the subject's remaining travel. With orthographic scale 1 the envelope's left edge lands at x=322 at both frames 32 and 48. Adjust the camera's x keys to change its margin. This is a manually keyed adaptation of the [Cinemachine framing dead zone](https://docs.unity3d.com/Packages/com.unity.cinemachine@2.10/manual/CinemachineBodyFramingTransposer.html).

At frame 52 the incoming drawer cue begins over the wide view. The outgoing paper cue continues until frame 68 over the insert. Each crosses the picture cut by eight frames, or 8,000 samples on this scene's 24 kHz clock. The deliberate overlap belongs to two independently editable tracks. This adapts the [split-edit technique](https://helpx.adobe.com/ca/premiere/desktop/edit-projects/trim-clips/perform-j-cuts-and-l-cuts.html).

From the project root, with a fresh output path:

```sh
rve validate examples/archive-cut/scene.json
rve preview-sheet examples/archive-cut/scene.json --frame 0 --frame 32 --frame 48 --frame 59 --frame 60 --columns 5 --output archive-poses.png
rve analyze-audio examples/archive-cut/scene.json
```

For another edit, move the incoming cue to the picture cut and compare the two readings. Preserve its source duration by moving both track endpoints. If the audience needs the sound to identify what they are seeing, keep the cue near the reveal. If it alerts them to something off screen, allow time to search the frame.

The envelope flap and wax outline use the same named SVG paths in both shots. The closer view adds a stamped ring and a sprig as separate editable layers. When changing the silhouette, edit the shared path once and inspect both scales. The extra detail belongs to the insert shot.

## Lower a background bed under a line

[ducking.json](ducking.json) is an editable audio timing study. Its foreground and background use the two original timing sounds in this directory. For a spoken scene, replace the foreground asset with the approved dialogue take and the background asset with the music. The picture is blank in this audio study.

The bed has three phase-aligned tracks reading the same asset, with identical source offset, loop and channel map. The floor track plays throughout at gain 0.25. Before the line, a second track at 0.75 fades out from scene sample 12000 to 24000. A third track at 0.75 fades in from 80000 to 92000. At 24 kHz, this yields half-second ramps and a hold across the entire foreground region. Total bed gain runs from 1 to 0.25 (about −12 dB) and returns to 1. Keeping all three source clocks aligned also preserves the music's position when its level recovers.

Set the fade endpoints on the output sample clock. For a different attenuation, choose floor gain `10^(dB/20)` and set each supplemental track's gain to one minus the floor. These tracks share the same waveform, so their linear gains add. For repeated lines with short pauses, extend the hold over the pause and listen before deciding to bring the music back. This is an authored dialogue interval inspired by [Audacity Auto Duck](https://manual.audacityteam.org/man/auto_duck.html).

```sh
rve validate examples/archive-cut/ducking.json
rve analyze-audio examples/archive-cut/ducking.json
```

## Let a sound motivate a cut

[Night register](night-register.json) is a six-second, 24 fps sound-led scene. A filing drawer slides shut in the first shot. Its latch rattles again while the night clerk is on screen. Her eyes move towards the sound. The final cut shows the open, empty drawer. The drawings use individually editable paths in [night-ink.svg](night-ink.svg). The two cues use the same local drawer recording substitute.

| Edit | Where to change it | Frame on the episode clock |
| --- | --- | --- |
| First latch | Root audio track `visible-latch` | 6 |
| Offscreen repetition | Root audio track `unseen-latch` | 72 |
| Eye movement | Composition `keeper`, layer `gaze`, local keys 46 and 49 | 78–81 |
| Reveal | Boundary between root composition layers `keeper` and `open` | 112 |

For a sound edit, move both endpoints of the second track by the same amount. For an acting edit, move only the two middle gaze keys. To extend the hold before the reveal, extend the keeper composition and its root layer together, then shift the open layer and extend the scene endpoint. Keep the same sound take across timing comparisons. The track's first sample and a perceptible rattle can land at different times. With a threshold of 0.02 the two first crossings of this mix occur at samples 11262 and 77262 on its 24 kHz clock.

```sh
rve preview-sheet examples/archive-cut/night-register.json --frame 18 --frame 77 --frame 82 --frame 112 --columns 2 --output night-poses.png
rve analyze-transients examples/archive-cut/night-register.json --threshold 0.02 --release-threshold 0.008 --refractory-samples 33000
rve render examples/archive-cut/night-register.json --single-file-pcm --output night-register.mp4
```

The scene is original. The directing reference is the use of recurring small sounds and pauses to guide attention in the [BFI interview with Earwig director Lucile Hadžihalilović](https://www.bfi.org.uk/interviews/lucile-hadzihalilovic-earwig).

### Caption the sound that drives the reveal

The [Turkish SRT](night-register.tr.srt) introduces the latch when the drawer is visible and identifies its repeated sound while the clerk is in frame. Its second caption ends before the drawer is shown. At 24 fps the two visible caption intervals are frames [12,38) and [78,104). Play the scene muted and check whether the viewer can connect the second sound to the first before seeing the open drawer.

To make a selectable WebVTT track with the native CLI, copy `night-register.json`, `night-ink.svg`, `drawer-rattle.wav` and `night-register.tr.srt` into the same fresh project directory, then run these commands there:

```sh
rve apply-subtitle-cues night-register.json --srt night-register.tr.srt --output caption-timing.json
rve export-subtitle-cues caption-timing.json --format vtt --output night-register.tr.vtt
```

For burned-in text use the same SRT with `caption-add` on a copy of the scene with a declared font. The review copy uses Noto Sans, size 23, width 560 and final baseline 344 on the 640×360 canvas. Check the hand, eyes and drawer label with the captions visible.
