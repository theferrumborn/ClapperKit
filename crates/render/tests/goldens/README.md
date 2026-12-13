# Reviewed original visual baselines

Default tests only read approved PNGs here and require `APPROVAL.json`. They never regenerate or approve images. Missing approval is a pending review failure, not a silently skipped regression test.

`candidates/` is review material generated only by the explicit `update_goldens --candidates` developer command after independent renderer numeric tests. Four CPU frames cover paint-lab frames 0, 6 and 11 and multilingual frame 6. Original fixture source/provenance is in `../fixtures/README.md`; fonts have their own OFL notices in the workspace assets folder.

After inspecting all candidate images, the explicit `--approve-reviewed` command additionally requires `RVE_VISUAL_REVIEWED=1` and `RVE_RENDER_NUMERIC_VALIDATED=1`. It checks each candidate against a fresh current CPU render before copying the PNG and recording its hash in `APPROVAL.json`. Do not set those flags merely to make a failing test pass.

CPU baselines are byte-exact regressions against reviewed current output. GPU comparison uses separately documented alpha-aware numeric metrics and tolerances. Neither a golden image nor CPU/GPU agreement proves the rendering algorithm independently correct; analytic color/alpha/impulse/order tests and human review remain separate gates.
