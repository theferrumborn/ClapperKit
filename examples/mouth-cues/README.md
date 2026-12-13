# Apply supplied mouth poses

The scene contains three editable mouth layers. The cue fixture uses the JSON mouthCues shape documented by [Rhubarb Lip Sync](https://github.com/DanielSWolf/rhubarb-lip-sync#json-format-json). It is authored data and does not require running Rhubarb. X is the resting closed mouth, D is the fully open mouth, and E is an intermediate open mouth.

    rve mouth-cues examples/mouth-cues/scene.json examples/mouth-cues/cues.json --map X=mouth-rest --map D=mouth-open --map E=mouth-wide --output examples/mouth-cues/animated.json

Each half-open cue begins at the first video frame at or after its decimal timestamp, using the exact rational scene rate. At 30000/1001 fps, 0.05 seconds maps to frame 2 and 0.15 seconds maps to frame 5. The default X pose fills gaps and holds after the final cue. Use --offset-frames to place the take on the owner clock. A cue that lands entirely between frames is reported and cannot appear in the sampled video. Cue numbers must be nonnegative ordinary decimals without exponent notation.

The command adds step opacity tracks to root mouth layers or, with --composition, layers in a named composition. The composition uses its local frame clock. Place or retime its instance to match the spoken recording. The command rejects missing or duplicate mappings, overlapping or out-of-range intervals, existing opacity tracks and retimed or partially visible layers. It also rejects mapped mouth layers whose opacity is controlled by a rig expression. The output is a fresh scene in the same project directory. Mouth drawings remain independently editable. Review the resulting frames alongside the actual recording.

The original portrait uses editable native vector layers for its hair, coat, face, features and three mouth contours. Inspect frames 0, 2, 5 and 9 in the resulting scene to see the held poses and the return to rest.

### Adjust poses while listening

Open the exact dialogue take in Audacity. Create a label track and mark a region from the desired beginning to the release of each visible mouth pose. Name the region with its mapped shape (such as D). Listen across the cut and revise the region edges. Export standard UTF-8 labels with start seconds, end seconds and shape separated by tabs. Supply a track containing mouth regions only. A point label has zero duration and cannot hold a pose.

```sh
rve mouth-cues examples/mouth-cues/scene.json examples/mouth-cues/cues.txt \
  --format audacity --map X=mouth-rest --map D=mouth-open --map E=mouth-wide \
  --output examples/mouth-cues/revised.json
```

The included label track produces the same poses as the JSON example. Cue times refer to the start of the sound file. When the take starts later in the shot, apply its placement once with `--offset-frames`. Gaps return to the rest pose. Standard region labels are supported; spectral rows have no pose meaning here. See [Audacity label format](https://manual.audacityteam.org/man/importing_and_exporting_labels.html).
