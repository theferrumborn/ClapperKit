---
name: rve-storyboard
description: Convert an approved story or screenplay into a timed, drawable RustVideo shot plan. Use for storyboard, çekim planı, altyazı, diyalog kurgusu, animatik, staging and 9:16 framing.
---

# Stage the cut before drawing the scene

Take the selected script version, episode clock, aspect ratio, identities and available rigs or vector parts. Give every shot a stable ID and a half-open frame range on the episode's root clock. If episodes are separate scene files, reset frame numbering at each episode. Compute shared boundaries from cumulative time and the project's rational frame rate so adjacent cuts meet at the same frame.

For each shot, record its beat, the starting image, visible action, ending image, sound cue and the framing that makes the change readable. Place characters in screen space and specify their facing, eyelines, hand and prop positions. Decide what motivates a camera move and what is revealed when the movement ends. In 9:16, preview at phone size with captions visible, especially when both speakers and a hand-held object compete for space.

| Shot / root frames | Action and camera | Sound and handoff |
|---|---|---|
| S01 [0,72) at 24 fps | Medium shot. Clerk screen-left slides the roster right with her left hand. Passenger closes her right hand on its top edge. | Paper scrapes at first movement. End on contact. |
| S02 [72,144) | Insert from the same camera side. Start with both hands at that edge. Clerk releases. Passenger turns the page. | The scrape stops at release. Hold the revealed name long enough to read. |

Board spoken cues on their own clock. A subtitle may change twice while a shot holds, or continue across a cut while the same line plays. Mark the word, sound or reaction that motivates each cut. For the bus scene, let the audience see both destinations, hear Ece’s question, then use the silence for the vote. Frame the shot with space for the actual longest line. See the [dialogue subtitle pass](../rve-video-production/references/dialogue-edit.md) when staging or repairing a subtitled short.

Map the board to existing scene layer IDs, compositions and their local clocks. Keep props that change hands independently editable. Use the production skill's planning and sequencing references for rig poses, transitions and clock mapping. When authorized to preview, use the project's actual CLI and a fresh output path. For the example above, inspect the first pose, both sides of the cut and the reveal:

```sh
rve validate scene.json
rve preview-sheet scene.json --frame 0 --frame 71 --frame 72 --frame 143 --columns 4 --output board-review.png
```

For separate episode files, inspect each file at its own boundary. For a timing or acting question, review the movement through the cut with the intended audio as well. Label a written board, a rendered still board and a timed animatic according to what was actually produced.

Staging and shot review draw on [Shuohao's staging guide](https://github.com/eternityspring/shuohao-skills/blob/main/skills/novel-staging/README.en.md) and [Zenstory's storyboard skill](https://github.com/zenstory-ai/drama-skills/tree/main/skills/short-drama-storyboard).

## Compile the approved board

Use `rve short-plan inspect examples/short-plan/plan.json` to check cast IDs, shot references and local dialogue against the source scenes. A shot's `start_frame` selects its **source** in-point. Dialogue starts at zero on the **trimmed shot** clock. To find a cue in the episode, add the durations of the preceding selected shots to its local frame. Recalculate after choosing an ending. For three successive reveals at frames 4, 9 and 14, use `group-entrance` with three ordered layer IDs, start 4 and stagger 5. Inspect the last layer's finish as well as the first reveal. See the [native authoring commands](../../docs/NATIVE_AUTHORING_REFERENCES.md).

## Group a scene into cuts

Group adjacent shots that share a dramatic beat and location. Give each cut a reason, such as an action, a listener's reaction, a detail, an establishing view or dialogue. Keep the action continuous through a segment, and record an explicit change when the location changes. Run the editable board against the selected short plan:

```sh
rve storyboard-segments examples/short-plan/plan.json examples/short-plan/board.json
```

The report calculates half-open shot and segment ranges from the selected plan's frame rate. It checks each shot appears in plan order. Its 8–15 second and 2–4 shot notes are optional editorial suggestions, not restrictions. The example is a short clock fixture and intentionally falls outside that duration. Check the claimed location and the actual action in each scene by reviewing the board and rendered material. This organization draws on [Huobao Drama's storyboard-breaker](https://github.com/chatfire-AI/huobao-drama/blob/24d4c17612e7/backend/workspace/skills/storyboard-breaker/SKILL.en.md).

## Record staging and review protected areas

For each selected shot, add a camera start view, end view and movement, plus each visible character's entry and exit in normalized screen coordinates and a gaze target. Enter protected caption or interface rectangles and important face, hand or prop rectangles at the start, middle and end when those poses need inspection. Coordinates run from zero to one with the origin at the upper left. Record these regions from the actual composition, including planned motion, and update them when the edit changes.

```sh
rve staging-review examples/short-plan/plan.json examples/short-plan/staging.json
```

The command matches staging shots against the selected plan and reports intersections between authored subject rectangles and protected regions. Edges that only touch have no overlap. Review every reported conflict in the rendered frame. Rectangles describe authored intent and do not inspect pixels, infer occlusion, validate the camera animation or ensure motion between sampled phases is clear. Use the production skill to preview the start, middle, end and cuts when media work is authorized. For shot construction and review, consult [Shuohao staging](https://github.com/eternityspring/shuohao-skills/blob/main/skills/novel-staging/SKILL.md), [ViMax shot descriptions](https://github.com/HKUDS/ViMax/blob/main/interfaces/shot_description.py), [Baoyu comic layouts](https://github.com/JimLiu/baoyu-skills/tree/main/skills/baoyu-comic/references/layouts) and [Zenstory scene review](https://github.com/zenstory-ai/drama-skills/blob/main/skills/short-drama-review/SKILL.md). Check shot axis, positions, eyelines, prop handling and cut handoffs while inspecting the actual scenes.

For each shot, pass its three `preview_source_frames` to `rve preview-sheet` on the reported scene relative to the plan. The corresponding `preview_episode_frames` locate the same poses in the assembled cut.

For the independent cut review, have a second reader annotate the last frame before a cut and the first frame after it. Mark the axis between the two speakers, camera side, screen-left/right positions, each gaze target and the hand holding a shared prop. If the camera crosses the axis, identify the frame that shows the crossing or the establishing view that reorients the viewer. Record a finding with both shot IDs, frames, the observed reversal, its effect on the action and which camera key, pose or cut point should change. Use the silent version to check whether the corrected motion reads without dialogue.

For a held shot and reverse, sample the finished stage with [the dialogue board](../../docs/COMPOSE_REFERENCE.md) after placing the two fixed eye marks. Inspect the first frame of each view and the last frame before it. Match the gold and teal markers to the speakers, compare their projected horizontal order with the actors' pupils, and inspect red camera arrows. A deliberate crossing needs a re-establishing shot or an explicit review note. Regenerate the board after editing the camera. For the [three-angle example](../../tools/compose/examples/dialogue_board.rs), use new output paths and inspect frames 23/24 and 47/48.

```sh
cargo run -q -p rve-compose --example dialogue_board -- dialogue.json > dialogue-board.json
rve preview-sheet dialogue.json --frame 23 --frame 24 --frame 47 --frame 48 --columns 2 --output angles.png
```

When the camera or speakers move, pass the actors' eye paths to `Stage::moving_dialogue_board`. A single frame-zero mark anchors a standing speaker. Use the same world points that drive the shot, including the height from each actor's ground anchor to their eyes. Save the board beside the scene. After a camera-only edit, [review the current camera](../../tools/compose/examples/review_axis.rs) against those marks. If the actors moved or timing changed, regenerate the marks first.

```sh
cargo run -q -p rve-compose --example review_axis -- dialogue.json composition/rve_group_0 backdrop dialogue-board.json --deny-breaks > axis-review.json
```

Exit code 2 means the report contains flagged intervals. For each [start, end), inspect start−1, start, end−1 and end where present, mapping local frames back to the episode clock. Check whether the audience sees the crossing and whether the following angle preserves the new screen order. For a deliberate reset, review the following sequence separately against its new opening side. The report samples integer frames and cannot establish continuous clearance or infer gaze from the artwork.

For moving subjects, first board a held frame and mark the edge of the usable space in the direction of travel. Let small motions play inside it. Once the subject reaches the edge, key the camera to preserve the desired lead room. Compare subject position and background movement before and after the pan. The [editable camera and sound study](../../examples/archive-cut/README.md) shows a 16-frame follow in an orthographic shot.

For a drawn side-to-back-to-front camera move, board the order of views before keying the camera. Track which eye, ear, shoulder and costume details can be seen at each angle. Keep a common body anchor and measure parallax on a recognizable piece of scenery. The [lookout turnaround](../../examples/lookout-turn/README.md) uses seven angle substitutions and a separate camera pan. Add intermediate drawings where a held angle makes the transition too abrupt.

For a historical map sequence, note each source map's date, creator and geographic extent on the board. Choose landmarks whose positions are documented for both dates. Keep one recognizable landmark visible through a wide-to-detail move, or re-establish it after the cut. Draw uncertain positions as a labeled area and keep the date, legend and destination clear of captions at the closest zoom. For a schematic map, label it as such. Check a second documented landmark before aligning a new layer. For accurate geographic registration, use multiple distributed control points and review alignment across the map. [Programming Historian on registering historical maps](https://programminghistorian.org/en/lessons/georeferencing-qgis)

For a suspense scene driven by sound, board three separate moments. Give a familiar sound a visible source, let it recur while its source is outside the frame, then choose when the character reacts. For example, establish a lift bell in an occupied lobby, hold on the night clerk when the bell rings again, then show the empty lift. Put the bell, reaction and door opening on separate cues so the editor can change the delay without shifting the dialogue. Listen once with the screen hidden to check whether the recurring sound is recognizable. Inspect the silent cut to see which information the clerk's acting conveys. [BFI interview with Earwig director Lucile Hadžihalilović](https://www.bfi.org.uk/interviews/lucile-hadzihalilovic-earwig)

Use the [night clerk sound edit](../../examples/archive-cut/README.md#let-a-sound-motivate-a-cut) to rehearse this timing with a real RVE scene. Compare the sound onset, first eye movement and reveal on the episode clock. Account for the start of the performance inside the audio file when judging a reaction delay.

The [Van Gölü locator scene](../../examples/van-lake-map/README.md) gives a reproducible map move with a shoreline polygon, a separate gazetteer point and screen-fixed legend. Keep the geometry type visible in the legend when sources provide different levels of detail. Check the actual data coverage before drawing a second outline.
