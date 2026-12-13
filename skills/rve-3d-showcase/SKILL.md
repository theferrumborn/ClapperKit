---
name: rve-3d-showcase
description: Direct studio-lit 3D PBR product showcases, glTF turntable demos, and 2D+3D hybrid motion videos in RustVideo using `model_3d`, procedural studio HDRI environments, unclamped HDR to `agx-tonemap-v1`, feathered ground shadows, thin-lens DOF, and Metal GPU verification.
---

# RustVideo 3D Studio PBR Showcase

For original scenes, default to [procedural drawing and modeling](../rve-procedural-modeling/SKILL.md) in Rust. Keep imported models optional and preserve any supplied references the brief requires.

Use this skill when producing a pure 3D or hybrid 2D+3D video in RustVideo (`rve motion` or `rve model`). Consult [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md) for element fields, [EFFECTS.md](../../docs/EFFECTS.md) for `agx-tonemap-v1`, and [SCENE_REFERENCE.md](../../docs/SCENE_REFERENCE.md) for native `scene3d` fields.

## Authoring Path Selection

For code-first productions start from [the Rust stage example](../../tools/compose/examples/atelier.rs).
Use `Stage::studio`, typed mesh sources, `Finish`, and `Stage::orbit` or `Stage::camera_path`.
Call `Film::validated_scene` before publishing a new file, then validate its asset paths
and preview representative frames with the CLI. See [the Compose reference](../../docs/COMPOSE_REFERENCE.md#native-production).
Inspect `gpu_profile` on an uncached GPU preview when diagnosing uploads or readback stalls.

1. **Multi-scene 2D+3D motion videos (recommended):** Author `motion.json` with `kind: "model_3d"` elements and compile with `rve motion compile`.
2. **Standalone 3D clip or linked GLB:** Run `rve model import model.glb --pbr --environment studio --agx --output scene.json` (or `--linked` for compact binary GLB reuse).
3. **VFX / compositing AOV passes:** Use `rve model depth` (depth, object ID, normals, emission, motion vectors, shadow catcher EXR) or `rve model beauty` (32-bit scene-linear HDR EXR).

## `model_3d` Studio Recipe

A single `kind: "model_3d"` element imports `.glb`/`.gltf` (including PNG and JPEG textures, normal maps, metallic-roughness maps, emissive maps, and skeletal skinning clips) and lowers cleanly into native Scene35 `scene3d` / `scene3d_textured` content:

```json
{
  "id": "hero-model",
  "kind": "model_3d",
  "source": "assets/product.glb",
  "x": 420,
  "y": 36,
  "width": 816,
  "height": 648,
  "pbr": true,
  "animation": "first",
  "environment": "studio",
  "lighting": "three_point",
  "shadow": true,
  "shadow_resolution": 1024,
  "ground_shadow": true,
  "tonemap": "agx",
  "camera_orbit": {
    "from_deg": -35.0,
    "to_deg": 40.0,
    "elevation_deg": 18.0,
    "fov_deg": 36.0,
    "distance_scale": 1.05,
    "easing": "ease_in_out"
  }
}
```

### Studio Lighting & Tone Mapping

- **`environment` presets (zero external `.hdr` needed):**
  - `"studio"` — neutral photographic softbox room (overhead + key + cool fill + rim).
  - `"warm_studio"` — warm amber/cream gallery lighting for metals, wood, and editorial heroes.
  - `"cool_studio"` — crisp cyan/ice-blue tech studio for hardware and UI objects.
  - `"sunset"` — golden-hour sky dome with low warm sun and violet zenith.
  - Or supply a safe project-relative `.hdr` path.
- **`tonemap` (Unclamped HDR → AgX):**
  - Attaching `"tonemap": "agx"` (or `{"kind": "agx", "exposure": 0.45, "contrast": 1.18, "saturation": 1.22, "mix": 1.0}`) automatically unlocks the renderer's unclamped linear HDR 3D output (`[0, 64]` linear on both CPU and Metal GPU) so studio softboxes and specular peaks roll off smoothly through `agx-tonemap-v1` instead of hard-clipping at `1.0`.
- **`lighting`:** `"key"` (single shadow-casting directional key) or `"three_point"` (key + cool fill + warm rim backlight).
- **`ground_shadow`:** Set `true` (or `{"color": [0.08, 0.1, 0.14], "opacity": 0.5, "scale": 2.4, "roughness": 0.88}`) to place a radial-feathered shadow-receiving disc beneath the model so cast `PCF3x3` shadows ground the object without visible square floor edges.

### Camera Framing & Depth of Field

- **Hero focal length:** Prefer `fov_deg: 34..42` for commercial product framing (avoid wide-angle distortion above `55`).
- **Turntable (`camera_orbit`):** Samples a circular arc with hemisphere-locked quaternion slerp and auto-fits distance across all angles so the model never clips frame edges.
- **Choreography (`camera_path`):** Supply ordered `waypoints: [{"frame", "yaw_deg", "elevation_deg", "distance_scale"}]` for crane-ups, dolly-ins, and arc reveals.
- **Isometric / technical shots:** Set `"camera": {"projection": "orthographic", "yaw_deg": 35, "elevation_deg": 30}`.
- **Thin-lens Depth of Field (`dof`):** Set `"dof": {"aperture": 0.03}` (auto-focuses on model center unless `focus_distance` or `focus_object` is given). Note that Scene35 DOF uses the four camera passes as aperture samples and automatically selects `samples: "center"`.

## Layout & File-Size Rules

- Pair transparent-background `model_3d` stages with dedicated asymmetric typography columns so text never overlaps the 3D subject.
- Inline expanded animated skinning models serialize per-frame geometry into JSON; keep total compiled `scene.json` under the 16 MiB admission cap (use `"animation": "rest"` on secondary models or `--linked` for standalone GLB scenes).

## Verification Gate (Mandatory Before Delivery)

Follow [rve-frame-review](../rve-frame-review/SKILL.md):
1. `rve motion compile motion.json --output scene.json`
2. `rve validate scene.json --backend gpu`
3. `rve qa-check scene.json --backend gpu --deny-issues`
4. `rve preview-sheet scene.json --backend gpu --review --output review.png` and visually inspect `review-beats.png`, `review-cuts.png`, and `review-phone.png` for clipping, framing headroom, shadow grounding, and highlight roll-off before final `rve render`.

## 6. Procedural 3D Blocks (`device_3d` & `extrude_3d`) and HDR Bloom / Cyclorama

When no `.glb` asset is needed, use native procedural 3D blocks (all sharing `environment`, `lighting`, `ground_shadow`, `cyclorama`, `bloom`, `tonemap`, `dof`, `camera_orbit`, and `camera_path`):

- **`device_3d`**: `"device": "phone" | "laptop" | "card"`, optional `"screen": "assets/ui.png"`, `"body_color"`, `"metallic"`, `"roughness"`, `"screen_emissive"`, `"lid_angle_deg"`.
- **`extrude_3d`**: `"text": "RVE 3D"` (extruded directly from the composition's TTF/OTF font with hole-bridging triangulation) or `"shape": "star" | "hex" | "ring" | "rounded_box"`, `"depth"`, `"color"`, `"metallic"`, `"roughness"`, `"emissive"`.
- **`bloom`**: `true` or `{ "threshold": 0.88, "knee": 0.25, "sigma": 10.0, "intensity": 0.40 }` — automatically runs unclamped in HDR *before* `agx-tonemap-v1` so emissive screens and hot metallic highlights bloom cleanly.
- **`cyclorama`**: `true` or `{ "color": [0.09, 0.11, 0.16], "scale": 2.6, "height": 2.2 }` — synthesizes a smooth curved 3D studio infinity-cove backdrop that catches 16-tap Vogel-disk soft shadows and depth-buffer contact AO.

## 7. 1080p/4K 3D Budgets, Mesh Hygiene & 2D+3D Hybrid Compositing

- **High-resolution sampling (`>= 1.5M px`):** `model_3d`, `device_3d`, and `extrude_3d` default to `samples: "center"` at 1080p/4K when HDRI `environment` is enabled and `dof` is omitted, staying comfortably within the `1_000_000_000` CPU/GPU parity work ceiling. Because `dof` requires 4 aperture passes (`fixed4`), frame 1080p+ DOF heroes inside a sub-canvas stage card or omit `environment` on non-hero passes.
- **Material & schema hygiene:**
  - Omit `"pbr"` entirely on matte terrain, sky backdrops, cycloramas, dark trim, and large water surfaces (never write `"pbr": null`). For wide water planes under a directional sun, non-PBR Blinn-Phong (`specular_rgb` + `shininess: 96..140`) produces crisp sun reflections without paying the `160×` HDRI specular candidate cost per pixel.
  - Keep `pbr.emissive_rgb` components within `[0.0, 1.0]`. Pair emissive accents with HDR `bloom` (`threshold: 0.75..0.85`, `sigma: 4.5..6.0` at 1080p) so highlights glow softly while preserving filter work headroom.
- **Geometry & normal hygiene:**
  - Never stack overlapping terrain/ground boxes or leave huge angled quads unsubdivided; subdivide wide floors, walls, cycloramas, and screens into `4×4..6×6` grids with `cull: "back"` so rotated triangle bounding boxes stay tight.
  - Compute smooth shared vertex normals (e.g., analytical derivatives) on water and curved surfaces rather than flat per-quad normals, preventing diamond-shaped specular faceting.
  - For pure-3D outdoor skies, match `clear_rgba` to the zenith vertex color and extend the backdrop wall above the highest camera tilt so no top-edge seam appears.
- **2D + 3D hybrid compositing:**
  - Set `clear_rgba: [0.0, 0.0, 0.0, 0.0]` on the `scene3d` layer over a 2D atmospheric sky/sun/cloud backdrop, and align the 3D directional key light with the 2D sun azimuth/elevation so cast shadows and water specular paths match the sky.
  - Author full-bleed 2D atmospheric overlays (`clouds`, water shimmer) at full canvas dimensions so moving foreground elements do not trigger false `content_overlap` QA errors, and keep gliding foreground silhouettes outside HUD card corners.
  - Static SVG/PNG layers are cached across frames in the GPU renderer's multi-slot LRU asset cache (`12` slots / `384 MiB`), keeping hybrid 2D+3D renders free of per-layer re-upload stalls.


