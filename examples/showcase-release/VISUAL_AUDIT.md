# Visual audit: preview candidates, not approval

The earlier inspected HUD study contained a small ring, three bars and large
empty regions; the earlier native-3D study consisted of a low-segment sphere
and box. Those were technical fixtures, not evidence of a polished composition.
The previous glass study had attractive color but little information hierarchy
or temporal storytelling. Higher output resolution alone would not repair these
scene-design limitations.

The new motion composition uses an editorial grid, large native type, a layered
vector field, three title states and a timed progress line. An initial transition
overlaid two unrelated phrases and was unreadable; it was changed to fade
through the background. The HUD adds a central wireframe globe, different
charts, status panels, small annotations and moving indicators; an overlap
between a meter and label was corrected. The 3D scene adds indexed torus and fin
geometry, six small satellites, two colored lights and camera/object motion.
It remains a stylized object study: highlights look like a simple Phong model,
not physically based metal; reflections, contact shadows and texture detail are
absent. Some HUD fine labels and 1-pixel lines may lose clarity in the video.
The motion backdrop is primarily a static SVG with moving overlay elements.

On one Apple M4 Metal host, selected hardware 3D pixels differed from CPU by up
to 87 codes; the opt-in canonical path stayed within 3 codes on three selected
frames. The two 2D showcase candidates stayed within 5 codes on selected frames.
This is not a universal antialiasing or GPU-parity claim. All previews and
videos use existing linear compositing; AV1 export uses BT.709 limited 4:2:0.
A one-second q80 pilot had raw decoded RGB mean error about 13.87 codes versus
the PNG, while an explicit assumed-BT.709 inverse comparison measured about
1.09 continuous sRGB codes on a black matte. Decoder transfer behavior and
viewing-display calibration are not established, and a global statistic does
not rule out local color fringes or ringing. See `docs/DECODED_COLOR.md`.

The final 12-second exports and all-frame timestamp checks are recorded in
the evidence ledger. Numeric results and AI technical inspection do not
replace the user's visual review; no professional-quality acceptance is claimed.
