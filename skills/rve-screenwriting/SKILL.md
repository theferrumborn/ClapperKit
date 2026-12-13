---
name: rve-screenwriting
description: Write or revise a short film, episodic 2D series or vertical microdrama for RustVideo. Use for senaryo, dizi, bölüm kartı, dialogue, a pilot or a season arc.
---

# Write a playable episode

Use the project's language. When a script already exists, mark what the user wants revised and retain the established events and character voices. Deliver the requested writing before considering a scene or export.

For a series, keep a short series bible beside the editable project. Include the recurring source of conflict, whose choices drive it, the season's ending if known and the relationships that change. Sketch two later episode premises to see whether that conflict can sustain a series. For a standalone short, a protagonist, a desire, an obstacle and a consequential choice can fit on one card.

Write one card per episode with its incoming situation, opening image or sound, character decision, immediate consequence and outgoing question or resolution. Follow through on earlier promises. A quiet ending works when a gesture changes what the audience understands. When an audience vote is requested, give each option a different consequence and record which branch the next episode follows.

Write scenes as actions a 2D performer can execute. Separate visible action, dialogue by speaker, sound and off-screen information. Give each line an intention and identify what the listener does during it. Replace an explanation with a visible action when that communicates the same information. For historical fiction, distinguish sourced events from invented characters and dialogue.

For dialogue-led shorts, hand the editor the exact Turkish lines with speaker and take IDs. Keep signs, title cards and voting copy in separate fields. A heading such as “Son sıfır” may name a scene; the line about Duru covering a digit still needs its own subtitle cues. When writing a vote, test both options as actions the character could take in the next shot. Give each a personal cost in the preceding scene. Reveal the outcome after the vote. “Sınav merkezine bin / Grup seçmelerine bin” leaves room for a second episode.

Estimate timing by reading the lines aloud in the intended language, allowing space for reactions and silence. Record provisional seconds while speech is unwritten or unsynthesized. Use the actual recorded durations when a timed board is needed. If dialogue overruns the shot, rewrite it or change the shot allocation.

**Handoff example.** E01 opens on a station clerk turning the roster face down. A passenger refuses to leave without hearing the last name. The clerk reads it aloud. At the cut, the passenger knows the name and her companion outside does not. Hand the beat IDs and the spoken line to the storyboard skill, and the different knowledge states to the continuity skill.

RustVideo routing from the repository root: use `skills/rve-storyboard/SKILL.md` for shots and `skills/rve-character-continuity/SKILL.md` for recurring characters. Keep writing files alongside the project as authoring notes, separate from engine scene JSON.

The season and character workflow draws on [screenwriting-skills](https://github.com/jtydhr88/screenwriting-skills). Episode openings, playable action and dialogue timing draw on [Shuohao's script guide](https://github.com/eternityspring/shuohao-skills/blob/main/skills/novel-script/README.en.md) and [Zenstory's writing skill](https://github.com/zenstory-ai/drama-skills/blob/main/skills/short-drama-write/SKILL.md).

## Build an audience choice

Draft two opening actions. Read each without its title and keep the one that makes the character's immediate problem visible. For a factual short, attach the source to each factual beat in authoring notes before turning it into dialogue. Review the two branches independently. If the vote offers “succeed / fail”, rewrite it as two actions with plausible costs, then write the first visible consequence of **each** action.

Use an editable short plan and choice graph for a playable handoff. From the repository root:

```sh
rve story-route examples/short-plan/choice-plan.json examples/short-plan/choices.json
rve story-route examples/short-plan/choice-plan.json examples/short-plan/choices.json --pick B --output examples/short-plan/selected-b.json
rve short-plan subtitles examples/short-plan/selected-b.json --output examples/short-plan/selected-b.srt
```

Review the pending options with no pick first. Compile each ending independently and read the final spoken cue. The sample uses one timing fixture for both endings. For production, replace each reference with its authored shot. Review spoken pacing against the actual recording before export.

For a voiced scene, hand over the spoken lines together with each listener's reaction and the reason the character changes pace or volume. Keep performance instructions outside the spoken text. Audition the exchange using the [Turkish dialogue workflow](../rve-video-production/references/turkish-voice-direction.md).

For a “you decide” episode, record the selected action before writing the next opening. Run `rve story-route examples/short-plan/choice-plan.json examples/short-plan/choices.json --pick B --handoff`. Read the final action and dialogue in `handoff.ending_shot`; the next shot must account for them. An unselected ending remains a draft alternative. This adapts the branch-and-continuity workflow in the [Stickman Shorts story kit](https://github.com/SyedBahjat/claude-stickman-shorts/tree/2fb64aa5c3e8/stories).

## Track knowledge and choice consequences

Keep a project-local episode ledger with one entry per character and beat. Record what each character knows, what they believe incorrectly, who knows each secret, and which promise or conflict remains open. Record the visible or spoken event that changes each field. Compare each character against the selected ending before writing the next opening. Keep unselected outcomes as alternatives.

For each audience choice, write both actions as things the character can actually do. Record the immediate consequence, personal cost, effect on another character, and the first shot of the following episode. Review both branches for a believable reason to choose them. If they reconverge, explain which consequences survive the merge. Show feelings through a playable gesture or dialogue when appropriate.

Review from the perspectives of the protagonist, another affected character and a first-time viewer. Report missing motivations, unexplained knowledge changes and unfulfilled promises with the affected beat and a proposed repair. These checks adapt the [Oh Story review workflow](https://github.com/zenstory-ai/oh-story-claudecode/blob/main/skills/story-review/SKILL.md) and the [Chinese Novelist chapter workflow](https://github.com/PenglongHuang/chinese-novelist-skill/blob/master/SKILL.md).

To inspect every branch in a JSON Canvas editor, export the validated graph. The canvas includes unselected alternatives and shared destination shots:

```sh
rve story-route examples/short-plan/choice-plan.json examples/short-plan/choices.json --canvas > episode.canvas
```

The canvas is an editable visualization based on the [JSON Canvas format](https://github.com/obsidianmd/obsidian-skills/blob/main/plugins/obsidian/skills/json-canvas/SKILL.md). Edit the choice graph to change RustVideo routing; the exported canvas is a visual snapshot.

For drama, psychological horror, historical fiction or map-led documentary, use the [genre direction reference](references/genre-direction.md) to select a playable action, stage a reveal or substantiate a historical claim.

## Send a selected episode to a screenplay editor

Use `rve short-plan fountain examples/short-plan/plan.json --output episode.fountain` with a fresh output path. For a branching episode, first resolve the audience's picks with `story-route --output` and pass the resulting selected plan. Each shot gets a numbered heading, followed by its authored action and dialogue in cast display names. A silent shot keeps its action. Two-line dialogue stays in the same speaker's block. Use the [Fountain syntax reference](https://fountain.io/syntax/) when editing the exported draft.

Keep timing, spoken text and branch decisions in the editable RustVideo plan. Copy approved writing changes back into that plan before rebuilding captions or speech. Literal opening note delimiters, reserved character-name syntax and spoken lines that read as parenthetical directions are flagged at export so a reader cannot silently hide or reclassify them.

For Turkish requests to turn a premise into a detailed writing and drawing prompt, use the [worked scene brief](references/scene-brief-tr.md). It includes a playable example, one controlled revision and a viewer question.

For individually usable drawing and acting prompts from an approved scene, use [shot prompts](../rve-shot-prompts/SKILL.md).

For dialogue revision or adapting interior thought into playable action, use the [Turkish dialogue workshop](references/dialogue-workshop-tr.md). It pairs a speaker-name swap with a drawn prop reveal.
