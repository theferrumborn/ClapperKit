---
name: rve-character-continuity
description: Track and review narrative and visual continuity of recurring RustVideo characters between shots, edits or episodes. Use for karakter devamlılığı, costume, pose, eyeline, props and who knows what.
---

# Carry a character through a cut

Keep a shared cast sheet beside the series project. Give each recurring character a stable story ID and record the RVE rig or asset IDs and versions used to draw them, identifying marks, proportions, silhouette and voice. Link existing artwork. Record which hand is anatomically left or right separately from where it appears on screen.

Store changing state in a small ledger. For each significant action record episode/shot/frame, character location, pose and facing, held objects and their condition, costume changes, and what each character has learned. Track a secret separately for the audience, its witnesses and people who were absent. Include only fields relevant to the cut. Mark an intentional time jump, viewpoint reversal or off-screen transfer and the cue by which the audience understands it.

Read the preceding shot's outgoing state before staging the next incoming pose. Reuse stable identity and versioned assets across episodes. Carry the pose and prop placement into actual layer or rig settings. If a prop changes owner, identify the contact frame, release frame and receiving hand. In a scene revision, trace the changed fact to its next dependent shot or episode and update that board and ledger entry.

| Boundary | Outgoing state | Incoming check |
|---|---|---|
| E01/S03 → E02/S01 | Passenger has roster in anatomical right hand. Clerk has released it. Companion waits outside and has heard no name. | Reopen on passenger with the same roster and hand. If companion speaks the name, script when and how it reached them. |

Run two distinct checks. Compare the rendered frames immediately before and after the cut for pose, scale, screen direction and visible prop ownership. Compare the dialogue and actions to the ledger for hidden knowledge, motivation and promises. Record the shot IDs of any discrepancy and the corrective edit. For writing-only requests, report the script check and leave the visual review pending until images exist.

The persistent story bible follows [screenwriting-skills](https://github.com/jtydhr88/screenwriting-skills), physical placement follows [Shuohao staging](https://github.com/eternityspring/shuohao-skills/blob/main/skills/novel-staging/README.en.md), and the separate review pass draws on [Zenstory review](https://github.com/zenstory-ai/drama-skills/tree/main/skills/short-drama-review). For the native drawing implementation, consult `docs/RIGS.md` and `skills/rve-video-production/references/sequencing.md` from the repository root.

## Compare a selected short plan

Use the native ledger check after choosing the actual branch. The small [example](../../examples/short-plan/continuity.json) covers costume and the drumsticks crossing two shots:

```sh
rve continuity-check examples/short-plan/plan.json examples/short-plan/continuity.json
```

Write an `incoming` and `outgoing` map for each shot ID in the plan. Each key names an observable or story fact such as `duru.costume`, `duru.facing`, `baget.location`, `ece.knows` or `scene.light_direction`. Use the same keys on both sides of every cut where the fact matters. A changed value needs a transition with the shot pair, key, exact `from`, exact `to` and a reason describing the visible action, time jump or other motivated change. Missing fields are listed as `uncovered` and unexplained changes as `mismatches`. Recheck after editing shot order or selecting another branch.

The check compares the written ledger. It does not derive state from the scene or approve unseen frames. Review the two rendered sides of the cut separately. This boundary review adapts [Toonflow's continuity checklist](https://github.com/HBAI-Ltd/Toonflow-app/blob/eecf51547af4/packages/teams/storyboardTeam/knowledge/continuity.md).

## Compare a production rule across revisions

Use [editorial comparison](../rve-video-production/references/editorial-comparison.md) to compare two cuts of one brief when a change is attributed to a model, a skill or the staging. Preserve each reviewer's shot-specific evidence and carry unobserved criteria forward.

For silhouette readability, joint pivots, draw order, contact poses and value hierarchy, follow the focused [2D acting reference](art-direction.md). It includes a frame-by-frame review of the existing `signal-robot` rig.

For an audience-selected episode, generate the selected plan beside its source and pass that exact plan to the ledger checker. Use a fresh output path.

```sh
rve story-route examples/short-plan/choice-plan.json examples/short-plan/choices.json --pick B --output examples/short-plan/selected-b.json
rve continuity-check examples/short-plan/selected-b.json examples/short-plan/choice-b-continuity.json --handoff
```

Use the returned `handoff.outgoing` facts when staging the next episode. A null handoff means the boundaries failed review or the final shot declares no outgoing facts. Confirm the visible hand and prop against the ending frame.
