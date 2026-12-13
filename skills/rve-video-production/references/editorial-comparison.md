# Compare an editorial decision across two revisions

Use this pass when testing whether a change to the directing skill, model or edit made a particular shot easier to understand.

1. Extract one actionable rule from a creator's published reference. Record the URL and section or timestamp, paraphrase the mechanism, and give an exception. For example, show both destinations before the vote unless discovering the second destination is itself the reveal. This method adapts [Cangjie](https://github.com/kangarooking/cangjie-skill).
2. Lock the brief, shot IDs, rubric, model settings, cast and source media. Change one factor and name each variant. If several factors change together, record that limitation before attributing a difference.
3. Review both variants with the same questions. The silent viewer describes the action they understood without hearing dialogue. The phone viewer checks whether captions hide the hand or face carrying the beat. The opening-seconds reviewer reports what decision they understood and the first frame where it became clear. These perspectives adapt the [visual storyteller](https://github.com/msitarzewski/agency-agents/blob/main/design/design-visual-storyteller.md), [Instagram](https://github.com/msitarzewski/agency-agents/blob/main/marketing/marketing-instagram-curator.md) and [TikTok](https://github.com/msitarzewski/agency-agents/blob/main/marketing/marketing-tiktok-strategist.md) role briefs.
4. Record one observation per shot, lens and question in each variant. Include the evidence location, such as the board panel or decoded frame. Use an unreviewed verdict and a reason when the relevant artifact is unavailable. Distinguish board observations from actual playback.
5. Compare the two independent records. This paired-case approach draws on [Promptfoo](https://github.com/promptfoo/promptfoo). The CLI compares recorded verdicts locally. A passing observation requires an actual reviewer.

The following illustrative board fixtures show an improvement and an outstanding playback check. Replace their example observations with your own.

```sh
rve editorial-compare examples/short-plan/review-baseline.json examples/short-plan/review-candidate.json
```

Investigate regressions individually. For a camera problem, compare the written shot description to the scene's camera keys and then to the decoded frames. Identify the earliest stage where the expected view diverges before assigning a fix.
