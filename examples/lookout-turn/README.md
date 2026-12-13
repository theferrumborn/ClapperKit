# A drawn character from seven angles

This three-second blocking study moves from the traveler's right profile around the back and across the left profile to the face. Angle changes come from drawing substitutions. A fixed-axis camera pans continuously across the depth-separated scenery to add parallax. The two techniques together suggest a change of viewpoint. The scene contains no freely orbitable character model.

The traveler shares the same ochre coat and scarf across the seven named compositions. At the rear the pack covers the coat, the face disappears and the tied hair becomes visible. The far shoulder conceals part of the pack in rear-quarter views. The front-quarter pose has its own nose and hairline. The profile and rear-quarter drawings reuse reflected shapes on the opposite side. When a design has an asymmetric scar, badge or fastener, place it on the correct anatomical side in each drawing.

The exposure boundaries on the 24 fps root clock are 0, 10, 20, 32, 42, 51, 61 and 72. Change two neighboring boundaries together when retiming a switch. Add a new drawing between them for a finer angular transition. Adjust camera travel separately from the drawing schedule. A spectator should be able to identify the character and direction from the silhouettes at the two sides of each switch.

```sh
rve validate examples/lookout-turn/scene.json
rve preview-sheet examples/lookout-turn/scene.json --frame 3 --frame 14 --frame 24 --frame 36 --frame 45 --frame 55 --frame 65 --columns 7 --output lookout-angles.png
```

[Seven rendered views](angles.png) · [Original vector drawings](lookout.svg) · [Toon Boom's angle naming and drawing substitution guidance](https://docs.toonboom.com/help/harmony-20/premium/rigging/name-draw-substitution.html)
