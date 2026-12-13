//! Scene validation and resource-budget admission.

use super::schema_migrate::{new_content, safe_relative_path, valid_color, valid_id};
use super::*;

impl Scene {
    pub fn validate(&self) -> Result<(), Vec<ValidationError>> {
        self.validate_with_limits(&ResourceLimits::default())
    }

    /// Validate aggregate embedded and captured native sources using each visual owner's clock.
    ///
    /// The callback resolves one already captured model without reopening its source.
    /// Its texture declarations use a private model-local scope. Owner Arcs remain alive
    /// until the pass finishes so allocator reuse cannot disguise a distinct owner.
    pub fn validate_with_resolved_models(
        &self,
        limits: &ResourceLimits,
        resolver: &mut dyn FnMut(&scene3d::Scene3dAsset) -> Result<ResolvedScene3d, String>,
    ) -> Result<(), Vec<ValidationError>> {
        self.validate_with_limits(limits)?;
        let mut check = Validator {
            limits,
            scene_version: self.schema_version,
            errors: Vec::new(),
            font_ids: BTreeSet::new(),
            assets: self
                .assets
                .iter()
                .map(|asset| (asset.id.as_str(), asset.kind))
                .collect(),
            asset_declarations: &self.assets,
            keyframes: 0,
            text_bytes: 0,
            vector_commands: 0,
            text_bindings: 0,
            scene3d_vertices: 0,
            scene3d_triangles: 0,
            scene3d_source_bytes: 0,
            scene3d_owners: BTreeSet::new(),
            texture3d_owners: BTreeSet::new(),
        };
        let mut retained_scenes = Vec::new();
        let mut retained_textures = Vec::new();
        let source_limit = limits
            .max_scene3d_source_bytes
            .min(limits.max_scene_bytes)
            .min(16 * 1_048_576);
        for (scope, visual) in std::iter::once((None, self.visual())).chain(
            self.compositions
                .iter()
                .enumerate()
                .map(|(index, definition)| (Some(index), definition.visual(self.seed))),
        ) {
            for (index, layer) in visual.layers.iter().enumerate() {
                let layer_path = scope.map_or_else(
                    || format!("layers[{index}]"),
                    |scope| format!("compositions[{scope}].layers[{index}]"),
                );
                for (content, suffix) in std::iter::once((&layer.content, "content")).chain(
                    layer
                        .mask
                        .iter()
                        .map(|mask| (&mask.content, "mask.content")),
                ) {
                    let path = format!("{layer_path}.{suffix}");
                    match content {
                        Content::Scene3d { scene } => check.native_source(
                            scene,
                            &format!("{path}.scene"),
                            visual.duration_frames,
                        ),
                        Content::Scene3dTextured { scene, textures } => {
                            check.native_source(
                                scene,
                                &format!("{path}.scene"),
                                visual.duration_frames,
                            );
                            check.native_textures(scene, textures, &self.assets, &path);
                        }
                        Content::Scene3dAsset(model) => {
                            let resolved = resolver(model).map_err(|message| {
                                vec![ValidationError {
                                    path: path.clone(),
                                    message,
                                }]
                            })?;
                            if model.animation.is_some() {
                                match resolved.animation_frames {
                                    Some(frames) if frames > 0 && frames <= visual.duration_frames => {}
                                    Some(_) => check.fail(&path, "captured model animation exceeds the visual owner's duration"),
                                    None => check.fail(&path, "captured model provider omitted animation duration"),
                                }
                            }
                            let existing_keys = check.keyframes;
                            check.native_source(
                                &resolved.scene,
                                &format!("{path}.scene"),
                                visual.duration_frames,
                            );
                            // Unselected clips must not silently change static captured models.
                            if model.animation.is_none() && check.keyframes != existing_keys {
                                check.fail(
                                    &path,
                                    "captured model resolution must not contain animation keys",
                                );
                            }
                            if let Some((textures, declarations)) = &resolved.textures {
                                check.native_textures(
                                    &resolved.scene,
                                    textures,
                                    declarations,
                                    &path,
                                );
                            }
                            // Reject before retaining another resolved owner when it exceeds the shared budget.
                            if check.scene3d_source_bytes <= source_limit {
                                retained_scenes.push(resolved.scene);
                                if let Some((textures, _)) = resolved.textures {
                                    retained_textures.push(textures);
                                }
                            }
                        }
                        _ => {}
                    }
                    if check.scene3d_vertices > limits.max_total_scene3d_vertices.min(131_072) {
                        check.fail(
                            &path,
                            "aggregate native 3D source vertices exceed resource budget",
                        );
                    }
                    if check.scene3d_triangles > limits.max_total_scene3d_triangles.min(65_536) {
                        check.fail(
                            &path,
                            "aggregate native 3D source triangles exceed resource budget",
                        );
                    }
                    if check.scene3d_source_bytes > source_limit {
                        check.fail(
                            &path,
                            "retained native 3D source capacities exceed resource budget",
                        );
                    }
                    if check.keyframes > limits.max_keyframes {
                        check.fail(&path, "native 3D animation keys exceed resource budget");
                    }
                    if !check.errors.is_empty() {
                        return Err(check.errors);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn validate_with_limits(
        &self,
        limits: &ResourceLimits,
    ) -> Result<(), Vec<ValidationError>> {
        // Bound library storage before allocating identity sets or walking definition contents.
        let declared_layers = self
            .compositions
            .iter()
            .fold(self.layers.len(), |count, definition| {
                count.saturating_add(definition.layers.len())
            });
        if self.compositions.len() > limits.max_compositions.min(256)
            || ((self.schema_version >= 5 || !self.compositions.is_empty())
                && declared_layers > limits.max_layers.min(4096))
        {
            return Err(vec![ValidationError {
                path: "compositions".into(),
                message: "definition or aggregate declared layer count exceeds resource budget"
                    .into(),
            }]);
        }
        // Bound all declared IDs before any per-path alias maps, including inactive/unused data.
        if let Err(error) = geometry::validate_declared_geometry_budget(self, limits) {
            return Err(vec![error]);
        }
        let mut check = Validator {
            limits,
            scene_version: self.schema_version,
            errors: Vec::new(),
            font_ids: BTreeSet::new(),
            assets: BTreeMap::new(),
            asset_declarations: &self.assets,
            keyframes: self.rig_keyframe_count(),
            text_bytes: 0,
            vector_commands: 0,
            text_bindings: 0,
            scene3d_vertices: 0,
            scene3d_triangles: 0,
            scene3d_source_bytes: 0,
            scene3d_owners: BTreeSet::new(),
            texture3d_owners: BTreeSet::new(),
        };
        if !matches!(self.schema_version, 1..=35) {
            check.fail(
                "schema_version",
                "only schema versions 1 through 35 are supported; explicit migration is required",
            );
        }
        if !self.authoring_instances.is_empty() {
            if self.schema_version < 18 {
                check.fail("authoring_instances", "instances require schema v18");
            }
            if self.authoring.is_some() {
                check.fail(
                    "authoring_instances",
                    "whole-scene and instance ownership cannot coexist",
                );
            }
            if self.authoring_instances.len() > 64 {
                check.fail("authoring_instances", "at most 64 instances are permitted");
            }
            let (mut instance_ids, mut owner_ids, mut composition_ids) =
                (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
            let mut metadata_bytes = 0usize;
            for (index, instance) in self.authoring_instances.iter().take(64).enumerate() {
                let path = format!("authoring_instances[{index}]");
                if instance.version != 1
                    || instance.recipe_revision == 0
                    || instance.compiler_version != "rve-recipe-1"
                {
                    check.fail(
                        &path,
                        "invalid instance version, recipe revision or compiler",
                    );
                }
                for (field, value) in [
                    ("recipe_id", &instance.recipe_id),
                    ("instance_id", &instance.instance_id),
                    ("owner_layer_id", &instance.owner_layer_id),
                    ("root_composition_id", &instance.root_composition_id),
                ] {
                    metadata_bytes = metadata_bytes.saturating_add(value.len());
                    if !valid_id(value) {
                        check.fail(format!("{path}.{field}"), "invalid identifier");
                    }
                }
                if !instance_ids.insert(instance.instance_id.as_str())
                    || !owner_ids.insert(instance.owner_layer_id.as_str())
                {
                    check.fail(&path, "instance and owner identifiers must be unique");
                }
                for (field, value) in [
                    ("storage_hash", &instance.storage_hash),
                    ("compiler_source_hash", &instance.compiler_source_hash),
                    (
                        "compiler_generated_digest",
                        &instance.compiler_generated_digest,
                    ),
                    ("subtree_digest", &instance.subtree_digest),
                ] {
                    metadata_bytes = metadata_bytes.saturating_add(value.len());
                    if value.len() != 64
                        || !value
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    {
                        check.fail(
                            format!("{path}.{field}"),
                            "must be a lowercase 64-character hash",
                        );
                    }
                }
                if instance.composition_ids.is_empty() || instance.composition_ids.len() > 256 {
                    check.fail(
                        format!("{path}.composition_ids"),
                        "one to 256 composition identifiers are required",
                    );
                }
                let mut has_root = false;
                for id in instance.composition_ids.iter().take(256) {
                    metadata_bytes = metadata_bytes.saturating_add(id.len());
                    has_root |= id == &instance.root_composition_id;
                    if !valid_id(id) || !composition_ids.insert(id.as_str()) {
                        check.fail(
                            format!("{path}.composition_ids"),
                            "invalid or shared composition identifier",
                        );
                    }
                }
                if !has_root {
                    check.fail(
                        format!("{path}.composition_ids"),
                        "root composition identifier is missing",
                    );
                }
                if instance.bindings.len() > 4096 {
                    check.fail(
                        format!("{path}.bindings"),
                        "at most 4096 bindings are permitted",
                    );
                }
                let mut member_ids = BTreeSet::new();
                for binding in instance.bindings.iter().take(4096) {
                    metadata_bytes = metadata_bytes
                        .saturating_add(binding.role.len())
                        .saturating_add(binding.member_id.len());
                    if binding.role.is_empty()
                        || binding.role.len() > 4096
                        || binding.role.chars().any(char::is_control)
                        || !valid_id(&binding.member_id)
                        || !member_ids.insert(binding.member_id.as_str())
                    {
                        check.fail(
                            format!("{path}.bindings"),
                            "invalid role or duplicate member identifier",
                        );
                    }
                }
            }
            // Bound all admitted metadata, independent of rendered frame duration.
            if metadata_bytes > 256 * 1024 {
                check.fail("authoring_instances", "instance metadata exceeds 256 KiB");
            }
        }
        if let Some(authoring) = &self.authoring {
            if self.schema_version < 17 {
                check.fail("authoring", "authoring requires schema v17");
            }
            for (field, value) in [
                ("recipe_id", authoring.recipe_id.as_str()),
                ("instance_id", authoring.instance_id.as_str()),
            ] {
                if !valid_id(value) {
                    check.fail(format!("authoring.{field}"), "must be a bounded identifier");
                }
            }
            if authoring.recipe_revision == 0 {
                check.fail("authoring.recipe_revision", "revision must be positive");
            }
            if authoring.compiler_version != "rve-recipe-1" {
                check.fail("authoring.compiler_version", "unsupported compiler version");
            }
            for (field, value) in [
                ("storage_hash", authoring.storage_hash.as_str()),
                (
                    "compiler_source_hash",
                    authoring.compiler_source_hash.as_str(),
                ),
                (
                    "compiler_generated_digest",
                    authoring.compiler_generated_digest.as_str(),
                ),
                (
                    "managed_scene_digest",
                    authoring.managed_scene_digest.as_str(),
                ),
            ] {
                if value.len() != 64
                    || !value
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                {
                    check.fail(
                        format!("authoring.{field}"),
                        "must be a lowercase 64-character hash",
                    );
                }
            }
            if authoring.bindings.len() > 4096 {
                check.fail("authoring.bindings", "at most 4096 bindings are permitted");
            }
            let mut binding_bytes = 0usize;
            let mut member_ids = BTreeSet::new();
            for (index, binding) in authoring.bindings.iter().enumerate() {
                binding_bytes = binding_bytes
                    .saturating_add(binding.role.len())
                    .saturating_add(binding.member_id.len());
                if binding.role.is_empty()
                    || binding.role.len() > 4096
                    || binding.role.chars().any(char::is_control)
                {
                    check.fail(
                        format!("authoring.bindings[{index}].role"),
                        "invalid bounded semantic role",
                    );
                }
                if !valid_id(&binding.member_id) || !member_ids.insert(binding.member_id.as_str()) {
                    check.fail(
                        format!("authoring.bindings[{index}].member_id"),
                        "invalid or duplicate generated member ID",
                    );
                }
            }
            if binding_bytes > 256 * 1024 {
                check.fail("authoring.bindings", "binding metadata exceeds 256 KiB");
            }
        }
        if self.schema_version < 9 && self.output.is_some() {
            check.fail("output", "output requires schema v9");
        }
        if let Some(temporal) = self
            .output
            .as_ref()
            .and_then(|output| output.temporal.as_ref())
        {
            if self.schema_version < 10 {
                check.fail("output.temporal", "temporal output requires schema v10");
            }
            if let Err(message) = temporal.validate() {
                check.fail("output.temporal", message);
            }
        }
        if self.name.trim().is_empty() || self.name.len() > 256 {
            check.fail(
                "name",
                "name must contain 1–256 UTF-8 bytes and not be blank",
            );
        }
        if self.width == 0
            || self.height == 0
            || u64::from(self.width) * u64::from(self.height) > limits.max_pixels
        {
            check.fail(
                "resolution",
                "positive dimensions within pixel budget required",
            );
        }
        if let Err(error) = self.fps.validate() {
            check.fail("fps", error.to_string());
        }
        if self.duration_frames == 0 {
            check.fail("duration_frames", "duration_frames must be positive");
        }
        if !valid_color(&self.background) {
            check.fail("background", "RGBA channels must be finite and in [0,1]");
        }
        if !limits.max_abs_coordinate.is_finite() || limits.max_abs_coordinate <= 0.0 {
            check.fail(
                "limits.max_abs_coordinate",
                "coordinate budget must be finite and positive",
            );
        }
        for (actual, maximum, path) in [
            (self.layers.len(), limits.max_layers, "layers"),
            (self.fonts.len(), limits.max_fonts, "fonts"),
            (self.assets.len(), limits.max_assets, "assets"),
        ] {
            if actual > maximum {
                check.fail(path, "collection count exceeds resource budget");
            }
        }
        // Reject oversized collections before allocating per-element sets or diagnostics.
        if self.layers.len() > limits.max_layers
            || self.fonts.len() > limits.max_fonts
            || self.assets.len() > limits.max_assets
        {
            return Err(check.errors);
        }
        for (index, font) in self.fonts.iter().enumerate() {
            let path = format!("fonts[{index}]");
            if !valid_id(&font.id) {
                check.fail(format!("{path}.id"), "invalid stable font ID");
            }
            if !check.font_ids.insert(&font.id) {
                check.fail(format!("{path}.id"), "duplicate font ID");
            }
            if !safe_relative_path(&font.path) {
                check.fail(
                    format!("{path}.path"),
                    "font path must be safe and project-relative",
                );
            }
            if font.family.trim().is_empty() || font.family.len() > 256 {
                check.fail(
                    format!("{path}.family"),
                    "font family must contain 1–256 UTF-8 bytes and not be blank",
                );
            }
        }
        // Validate every declared scope, including dormant definitions, before rendering.
        let scope_refs = self.compositions.iter().fold(
            self.font_scope.as_ref().map_or(0, Vec::len),
            |count, composition| {
                count.saturating_add(composition.font_scope.as_ref().map_or(0, Vec::len))
            },
        );
        if scope_refs > 4096 {
            check.fail(
                "font_scope",
                "aggregate font scope references exceed resource budget",
            );
            return Err(check.errors);
        }
        let global: BTreeSet<&str> = self.fonts.iter().map(|font| font.id.as_str()).collect();
        validate_font_scope(
            &mut check,
            self.font_scope.as_deref(),
            &global,
            "font_scope",
            self.schema_version,
        );
        let root_scope: BTreeSet<&str> = self.font_scope.as_ref().map_or_else(
            || global.clone(),
            |scope| scope.iter().map(String::as_str).collect(),
        );
        validate_scoped_layers(&mut check, &self.layers, &root_scope, "layers");
        for (index, definition) in self.compositions.iter().enumerate() {
            let path = format!("compositions[{index}]");
            validate_font_scope(
                &mut check,
                definition.font_scope.as_deref(),
                &global,
                &format!("{path}.font_scope"),
                self.schema_version,
            );
            let effective: BTreeSet<&str> = definition.font_scope.as_ref().map_or_else(
                || root_scope.clone(),
                |scope| scope.iter().map(String::as_str).collect(),
            );
            validate_scoped_layers(
                &mut check,
                &definition.layers,
                &effective,
                &format!("{path}.layers"),
            );
        }
        for (index, asset) in self.assets.iter().enumerate() {
            let path = format!("assets[{index}]");
            if !valid_id(&asset.id) {
                check.fail(format!("{path}.id"), "invalid stable asset ID");
            }
            if check.assets.insert(&asset.id, asset.kind).is_some() {
                check.fail(format!("{path}.id"), "duplicate asset ID");
            }
            if !safe_relative_path(&asset.path) {
                check.fail(
                    format!("{path}.path"),
                    "asset path must be safe and project-relative",
                );
            }
            if asset.kind == AssetKind::Hdr {
                if self.schema_version < 35 {
                    check.fail(format!("{path}.kind"), "HDR assets require schema v35");
                }
                if !std::path::Path::new(&asset.path)
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value.eq_ignore_ascii_case("hdr"))
                {
                    check.fail(format!("{path}.path"), "HDR assets require a .hdr file");
                }
            }
            if asset.kind == AssetKind::Glb {
                if self.schema_version < 35 {
                    check.fail(format!("{path}.kind"), "model assets require schema v35");
                }
                if !std::path::Path::new(&asset.path)
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value.eq_ignore_ascii_case("glb"))
                {
                    check.fail(format!("{path}.path"), "model assets require a .glb file");
                }
            }
            if self.schema_version < 24 && asset.kind == AssetKind::Clip {
                check.fail(format!("{path}.kind"), "clip assets require schema v24");
            }
        }
        if self.schema_version == 1 && !self.assets.is_empty() {
            check.fail("assets", "schema v1 does not support assets");
        }
        if let Some(audio) = &self.audio {
            if self.schema_version < 27 {
                for (index, track) in audio.tracks.iter().enumerate() {
                    if track.transition.is_some() {
                        check.fail(
                            format!("audio.tracks[{index}].transition"),
                            "audio transition requires schema v27",
                        );
                    }
                }
            }
            if self.schema_version < 26 {
                for (index, track) in audio.tracks.iter().enumerate() {
                    if track.playback_rate.is_some() {
                        check.fail(
                            format!("audio.tracks[{index}].playback_rate"),
                            "playback rate requires schema v26",
                        );
                    }
                }
            }
            if self.schema_version < 3 {
                check.fail(
                    "audio",
                    "schema v1/v2 do not support audio; migrate explicitly",
                );
            }
            check
                .errors
                .extend(audio.validation_errors(self.fps, self.duration_frames, limits));
        }
        check
            .errors
            .extend(audio_driver::validation_errors(self, limits));
        let mut total_effects = 0usize;
        // Definitions share global inputs and counters; only layer identities and clocks are local.
        for (scope, visual) in std::iter::once((None, self.visual())).chain(
            self.compositions
                .iter()
                .enumerate()
                .map(|(index, definition)| (Some(index), definition.visual(self.seed))),
        ) {
            let camera_path = scope.map_or_else(
                || "camera".into(),
                |index| format!("compositions[{index}].camera"),
            );
            if let Some(camera) = visual.camera {
                if self.schema_version < 6 {
                    check.fail(&camera_path, "camera requires schema v6");
                }
                check.camera(camera, visual.duration_frames, &camera_path);
            }
            if let Some(canvas) = visual.pixel_canvas {
                let canvas_path = scope.map_or_else(
                    || "output.pixel_canvas".into(),
                    |index| format!("compositions[{index}].pixel_canvas"),
                );
                if self.schema_version < 12 {
                    check.fail(&canvas_path, "pixel canvas requires schema v12");
                }
                check.pixel_canvas(canvas, visual.width, visual.height, &canvas_path);
            }
            let mut ids = BTreeSet::new();
            let mut work_events = Vec::new();
            let mut work_layers = Vec::new();
            for (index, layer) in visual.layers.iter().enumerate() {
                let path = scope.map_or_else(
                    || format!("layers[{index}]"),
                    |scope| format!("compositions[{scope}].layers[{index}]"),
                );
                if self.schema_version < 35
                    && (native_content_uses_pbr(&layer.content)
                        || layer
                            .mask
                            .as_ref()
                            .is_some_and(|mask| native_content_uses_pbr(&mask.content)))
                {
                    check.fail(&path, "native 3D PBR requires schema v35");
                }
                if self.schema_version < 35
                    && (native_content_uses_lens(&layer.content)
                        || layer
                            .mask
                            .as_ref()
                            .is_some_and(|mask| native_content_uses_lens(&mask.content)))
                {
                    check.fail(&path, "native 3D depth of field requires schema v35");
                }
                if self.schema_version < 15
                    && (matches!(layer.content, Content::Scene3d { .. })
                        || layer
                            .mask
                            .as_ref()
                            .is_some_and(|mask| matches!(mask.content, Content::Scene3d { .. })))
                {
                    check.fail(&path, "native 3D content requires schema v15");
                }
                if self.schema_version < 14
                    && (matches!(layer.content, Content::GlyphField { .. })
                        || layer
                            .mask
                            .as_ref()
                            .is_some_and(|mask| matches!(mask.content, Content::GlyphField { .. })))
                {
                    check.fail(&path, "glyph distance fields require schema v14");
                }
                if self.schema_version < 13
                    && (matches!(layer.content, Content::BrushStroke { .. })
                        || layer.mask.as_ref().is_some_and(|mask| {
                            matches!(mask.content, Content::BrushStroke { .. })
                        }))
                {
                    check.fail(&path, "brush strokes require schema v13");
                }
                if self.schema_version < 12
                    && (layer.sampling.is_some()
                        || matches!(layer.content, Content::IndexedImage { .. })
                        || layer.mask.as_ref().is_some_and(|mask| {
                            matches!(mask.content, Content::IndexedImage { .. })
                        })
                        || layer.effects.iter().any(Effect::requires_v12))
                {
                    check.fail(
                        &path,
                        "sampling, indexed content and pixel effects require schema v12",
                    );
                }
                check.sampling(layer, &format!("{path}.sampling"));
                if let Some(geometry) = &layer.geometry {
                    if self.schema_version < 11 {
                        check.fail(
                            format!("{path}.geometry"),
                            "geometry modifiers require schema v11",
                        );
                    }
                    check.errors.extend(geometry.validation_errors(
                        layer,
                        limits,
                        &format!("{path}.geometry"),
                    ));
                }
                if self.schema_version < 7
                    && (layer.text_motion.is_some() || layer.karaoke.is_some())
                {
                    check.fail(&path, "text_motion and karaoke require schema v7");
                }
                if let Some(layout) = &layer.text_layout {
                    if self.schema_version < 31 && layer.gradient.is_some() {
                        check.fail("text_layout", "gradient text requires v31");
                    }
                    if self.schema_version < 29 {
                        check.fail(
                            format!("{path}.text_layout"),
                            "text layout requires schema v29",
                        );
                    }
                    if self.schema_version < 30
                        && (layout.direction.is_some()
                            || !layout.baseline.is_alphabetic()
                            || matches!(
                                layout.alignment,
                                CanvasTextAlign::Start | CanvasTextAlign::End
                            ))
                    {
                        check.fail(format!("{path}.text_layout"), "Canvas text direction, baseline and start/end alignment require schema v30");
                    }
                    if !matches!(layer.content, Content::Text { .. }) {
                        check.fail(
                            format!("{path}.text_layout"),
                            "Canvas text layout requires text content",
                        );
                    }
                    if visual.pixel_canvas.is_some() {
                        check.fail(
                            format!("{path}.text_layout"),
                            "Canvas text layout is not supported inside a strict pixel canvas",
                        );
                    }
                    if layout.max_width.is_some_and(|width| !check.positive(width)) {
                        check.fail(
                            format!("{path}.text_layout.max_width"),
                            "max_width must be positive and finite within coordinate limits",
                        );
                    }
                    if layer.text_motion.is_some() || layer.karaoke.is_some() {
                        check.fail(format!("{path}.text_layout"), "Canvas text layout with text motion, karaoke or gradient is not supported");
                    }
                    if let Content::Text { text, .. } = &layer.content {
                        // Canvas importer normalizes ASCII whitespace; manual edits remain single-line.
                        if text.chars().any(|c| {
                            matches!(
                                c,
                                '\n' | '\r'
                                    | '\t'
                                    | '\u{000b}'
                                    | '\u{000c}'
                                    | '\u{0085}'
                                    | '\u{2028}'
                                    | '\u{2029}'
                            )
                        }) {
                            check.fail(
                                format!("{path}.content.text"),
                                "Canvas text layout requires a single normalized line",
                            );
                        }
                    }
                }
                if self.schema_version < 9
                    && (layer.backdrop.is_some()
                        || matches!(layer.content, Content::LiquidField { .. })
                        || layer.mask.as_ref().is_some_and(|mask| {
                            matches!(mask.content, Content::LiquidField { .. })
                        })
                        || layer.effects.iter().any(Effect::requires_v9))
                {
                    check.fail(
                        &path,
                        "backdrop, liquid fields and new effects require schema v9",
                    );
                }
                if let Some(backdrop) = &layer.backdrop {
                    check.backdrop(backdrop, &format!("{path}.backdrop"));
                }
                check.text_features(layer, self.audio.as_ref(), &path);
                if self.schema_version < 3
                    && (layer.timeline.is_some()
                        || layer.motion_path.is_some()
                        || matches!(layer.content, Content::Particles { .. })
                        || layer
                            .mask
                            .as_ref()
                            .is_some_and(|mask| matches!(mask.content, Content::Particles { .. })))
                {
                    check.fail(
                        &path,
                        "schema v1/v2 do not support timelines, motion paths or particles",
                    );
                }
                if !valid_id(&layer.id) {
                    check.fail(format!("{path}.id"), "invalid stable layer ID");
                }
                if !ids.insert(&layer.id) {
                    check.fail(format!("{path}.id"), "duplicate layer ID");
                }
                if !valid_color(&layer.color) {
                    check.fail(
                        format!("{path}.color"),
                        "RGBA channels must be finite and in [0,1]",
                    );
                }
                let end = layer.end_frame.unwrap_or(visual.duration_frames);
                if layer.start_frame >= end || end > visual.duration_frames {
                    check.fail(
                        format!("{path}.start_frame"),
                        "layer window must be nonempty and contained in project duration",
                    );
                }
                if self.schema_version == 1
                    && (new_content(&layer.content)
                        || layer.gradient.is_some()
                        || layer.mask.is_some()
                        || !layer.effects.is_empty())
                {
                    check.fail(&path, "schema v1 does not support SVG/image/gradient/mask/effects; migrate explicitly");
                }
                if self.schema_version < 4
                    && (matches!(layer.content, Content::Vector { .. })
                        || layer
                            .mask
                            .as_ref()
                            .is_some_and(|mask| matches!(mask.content, Content::Vector { .. })))
                {
                    check.fail(
                        &path,
                        "schema v1/v2/v3 do not support vector content; migrate explicitly to v4",
                    );
                }
                if self.schema_version < 5 && matches!(layer.content, Content::Composition { .. }) {
                    check.fail(&path, "composition content requires schema v5");
                }
                if layer
                    .mask
                    .as_ref()
                    .is_some_and(|mask| matches!(mask.content, Content::Composition { .. }))
                {
                    check.fail(
                        format!("{path}.mask.content"),
                        "composition content is not supported in masks",
                    );
                }
                if let Some(depth) = &layer.depth {
                    if self.schema_version < 6 {
                        check.fail(format!("{path}.depth"), "depth requires schema v6");
                    }
                    if visual.camera.is_none() {
                        check.fail(
                            format!("{path}.depth"),
                            "depth requires its owning visual camera",
                        );
                    }
                    let duration = layer
                        .timeline
                        .as_ref()
                        .and_then(|timeline| timeline.stages.last())
                        .map_or(visual.duration_frames, |stage| {
                            stage.mapping.duration_frames
                        });
                    check.depth(depth, duration, &format!("{path}.depth"));
                }
                if let Some(rate) = layer.clip_clock {
                    if self.schema_version < 25 {
                        check.fail(
                            format!("{path}.clip_clock"),
                            "clip clock requires schema v25",
                        );
                    }
                    if !matches!(layer.content, Content::VideoClip { .. }) {
                        check.fail(
                            format!("{path}.clip_clock"),
                            "clip clock requires video clip content",
                        );
                    }
                    if rate.validate().is_err() {
                        check.fail(
                            format!("{path}.clip_clock"),
                            "clip clock rate must be positive",
                        );
                    }
                }
                check.content(
                    &layer.content,
                    &format!("{path}.content"),
                    layer.content_duration(self.schema_version, visual.duration_frames),
                );
                check.motion(
                    layer.transform,
                    &layer.animations,
                    layer
                        .timeline
                        .as_ref()
                        .and_then(|timeline| timeline.stages.last())
                        .map(|stage| stage.mapping.duration_frames)
                        .unwrap_or(visual.duration_frames),
                    &path,
                );
                if let Some(timeline) = &layer.timeline {
                    if self.schema_version < 3 {
                        check.fail(
                            format!("{path}.timeline"),
                            "schema v1/v2 do not support local timelines",
                        );
                    }
                    if let Err(error) = timeline.validate(limits.max_timeline_depth.min(16)) {
                        check.fail(format!("{path}.timeline"), error.to_string());
                    }
                }
                if let Some(gradient) = &layer.gradient {
                    if self.schema_version < 32 && matches!(gradient, Gradient::LinearSrgb { .. }) {
                        check.fail(
                            format!("{path}.gradient"),
                            "sRGB gradient interpolation requires schema v32",
                        );
                    }
                    // Hard stops are a Scene33 contract of the Canvas/sRGB variant only.
                    check.gradient(
                        gradient,
                        &format!("{path}.gradient"),
                        self.schema_version >= 33
                            && matches!(gradient, Gradient::LinearSrgb { .. }),
                    );
                }
                if let Some(mask) = &layer.mask {
                    if matches!(mask.content, Content::VideoClip { .. }) {
                        check.fail(
                            format!("{path}.mask.content"),
                            "video clip content is not supported in masks",
                        );
                    }
                    check.content(
                        &mask.content,
                        &format!("{path}.mask.content"),
                        visual.duration_frames,
                    );
                    check.motion(
                        mask.transform,
                        &mask.animations,
                        visual.duration_frames,
                        &format!("{path}.mask"),
                    );
                }
                total_effects = total_effects.saturating_add(layer.effects.len());
                if layer.effects.len() > limits.max_effects_per_layer {
                    check.fail(
                        format!("{path}.effects"),
                        "per-layer effect count exceeds resource budget",
                    );
                }
                let mut layer_work = pixel::indexed_paint_work(layer, visual.width, visual.height);
                for (effect_index, effect) in layer.effects.iter().enumerate() {
                    let effect_path = format!("{path}.effects[{effect_index}]");
                    check.effect(effect, &effect_path);
                    match effect.work(visual.width, visual.height) {
                        Ok(work) => layer_work = layer_work.saturating_add(u128::from(work)),
                        Err(error) => check.fail(effect_path, error.message),
                    }
                }
                if let Some(backdrop) = &layer.backdrop {
                    match backdrop.work(visual.width, visual.height) {
                        Ok(work) => layer_work = layer_work.saturating_add(u128::from(work)),
                        Err(error) => check.fail(format!("{path}.backdrop"), error.message),
                    }
                }
                if layer.start_frame < end && end <= visual.duration_frames && layer_work != 0 {
                    work_events.push((layer.start_frame, true, layer_work));
                    work_events.push((end, false, layer_work));
                    work_layers.push((layer.start_frame, end, layer_work, layer.id.as_str()));
                }
            }
            // Exclusive ends sort before starts, so nonoverlapping layers do not consume a joint frame budget.
            work_events.sort_by_key(|(frame, starts, _)| (*frame, *starts));
            let mut current = 0u128;
            // The true peak, not the first partial sum above the limit, is what an author must cut.
            let mut peak = (0u128, 0u64);
            for (frame, starts, work) in work_events {
                if starts {
                    current += work;
                } else {
                    current -= work;
                }
                if current > peak.0 {
                    peak = (current, frame);
                }
            }
            if peak.0 > u128::from(limits.max_filter_work) {
                let active = || {
                    work_layers
                        .iter()
                        .filter(|(start, end, ..)| *start <= peak.1 && peak.1 < *end)
                };
                let (.., largest, id) = active().max_by_key(|layer| layer.2).unwrap();
                check.fail(
                    "layers.effects",
                    format!(
                        "peak active filter work exceeds per-frame resource budget: requested {}, allowed {} in owner {scope:?}; at frame {} {} filtered layers are active and layer {id:?} alone requests {largest}. A blur, glow or shadow costs 2*width*height*(2*ceil(3*sigma)+1) whatever the layer's size, because the filter passes run over owner-sized buffers; lower sigma or overlap fewer blurred layers in time",
                        peak.0,
                        limits.max_filter_work,
                        peak.1,
                        active().count(),
                    ),
                );
            }
        }
        if total_effects > limits.max_total_effects {
            check.fail(
                "layers.effects",
                "total effect count exceeds resource budget",
            );
        }
        if check.vector_commands > limits.max_total_vector_commands {
            check.fail(
                "layers.vector",
                "aggregate inline vector commands exceed resource budget",
            );
        }
        // Source declaration limits are global, while active render work is admitted per exposure later.
        if check.scene3d_vertices > limits.max_total_scene3d_vertices.min(131_072) {
            check.fail(
                "layers.content.scene.meshes",
                "aggregate native 3D source vertices exceed resource budget",
            );
        }
        if check.scene3d_triangles > limits.max_total_scene3d_triangles.min(65_536) {
            check.fail(
                "layers.content.scene.meshes",
                "aggregate native 3D source triangles exceed resource budget",
            );
        }
        if check.scene3d_source_bytes
            > limits
                .max_scene3d_source_bytes
                .min(limits.max_scene_bytes)
                .min(16 * 1_048_576)
        {
            check.fail(
                "layers.content.scene",
                "retained native 3D source capacities exceed resource budget",
            );
        }
        if check.keyframes > limits.max_keyframes {
            check.fail(
                "layers.animations",
                "total layer/mask keyframes exceed resource budget",
            );
        }
        if check.text_bytes > limits.max_text_bytes {
            check.fail(
                "layers.content.text",
                "total layer/mask text bytes exceed resource budget",
            );
        }
        if check.text_bindings > limits.max_audio_cues.min(100_000) {
            check.fail(
                "layers.karaoke.bindings",
                "aggregate karaoke binding count exceeds resource budget",
            );
        }
        check
            .errors
            .extend(self.composition_validation_errors(limits));
        check.errors.extend(self.rig_validation_errors(limits));
        check
            .errors
            .extend(pixel_strict::validate_strict_declarations(self, limits));
        if let Err(errors) = validate_procedural(self, &ProceduralLimits::default()) {
            check.errors.extend(errors);
        }
        if check.errors.is_empty() {
            Ok(())
        } else {
            Err(check.errors)
        }
    }
}

impl Layer {
    /// Keyframe limit for the layer content's authored time coordinates.
    pub fn content_duration(&self, schema_version: u32, owner_duration: u64) -> u64 {
        if let Some(stage) = self
            .timeline
            .as_ref()
            .and_then(|timeline| timeline.stages.last())
        {
            return stage.mapping.duration_frames;
        }
        // These sources sample the owner clock without an explicit mapping. Earlier 3D contracts
        // retain their published admission limit, including their shorter bound on trimmed layers.
        let owner_clock = matches!(
            self.content,
            Content::LiquidField { .. } | Content::GlyphField { .. }
        ) || (schema_version >= 35
            && matches!(
                self.content,
                Content::Scene3d { .. } | Content::Scene3dTextured { .. }
            ));
        if owner_clock {
            owner_duration
        } else {
            self.end_frame
                .unwrap_or(owner_duration)
                .saturating_sub(self.start_frame)
        }
    }

    /// Create a neutral full-duration layer with no inherited source-specific settings.
    pub fn for_duration(id: String, content: Content, duration: u64) -> Self {
        // Construct a fresh layer so video clocks and other source-specific settings never leak.
        Self {
            id,
            content,
            color: [1.0; 4],
            transform: Default::default(),
            animations: Vec::new(),
            start_frame: 0,
            end_frame: Some(duration),
            gradient: None,
            mask: None,
            effects: Vec::new(),
            timeline: None,
            motion_path: None,
            depth: None,
            text_motion: None,
            karaoke: None,
            rig_attachment: None,
            rig_playback: None,
            backdrop: None,
            geometry: None,
            sampling: None,
            audio_driver: None,
            clip_clock: None,
            text_layout: None,
        }
    }

    pub fn is_active_sample(&self, sample: FrameSample, duration: u64) -> bool {
        sample.active(self, duration)
    }
    pub fn local_sample(&self, sample: FrameSample) -> Option<FrameSample> {
        sample.local(self)
    }
    pub fn vector_sample(&self, sample: FrameSample) -> Option<FrameSample> {
        sample.origin_local(self)
    }
    pub fn composition_sample(&self, sample: FrameSample) -> Option<FrameSample> {
        sample.origin_local(self)
    }
    pub fn evaluated_transform_sample(&self, sample: FrameSample) -> Transform {
        sample.layer_transform(self)
    }
    pub fn is_active(&self, frame: u64, duration: u64) -> bool {
        frame >= self.start_frame
            && frame < self.end_frame.unwrap_or(duration)
            && frame < duration
            && self.local_frame(frame).is_some()
    }
    pub fn evaluated_transform(&self, frame: u64) -> Transform {
        evaluate_transform(
            self.transform,
            &self.animations,
            self.local_frame(frame).unwrap_or(0),
        )
    }
    /// Version-four vector content starts at layer zero unless an explicit timeline supplies its clock.
    pub fn vector_frame(&self, frame: u64) -> Option<u64> {
        if self.timeline.is_some() {
            self.local_frame(frame)
        } else {
            frame.checked_sub(self.start_frame)
        }
    }
    /// Composition content has its own zero-based clock, preserving older leaf clock semantics.
    pub fn composition_frame(&self, frame: u64) -> Option<u64> {
        if self.timeline.is_some() {
            self.local_frame(frame)
        } else {
            frame.checked_sub(self.start_frame)
        }
    }
    pub fn local_frame(&self, frame: u64) -> Option<u64> {
        match &self.timeline {
            // Validation precedes rendering; a failed mapping is inactive, never an unchecked clock.
            Some(timeline) => timeline
                .map(frame, 16)
                .ok()
                .flatten()
                .map(|sample| sample.local_frame),
            None => Some(frame),
        }
    }
}

impl Mask {
    pub fn evaluated_transform_sample(&self, sample: FrameSample) -> Transform {
        sample.transform(self.transform, &self.animations)
    }
    pub fn evaluated_transform(&self, frame: u64) -> Transform {
        evaluate_transform(self.transform, &self.animations, frame)
    }
}

fn evaluate_transform(mut transform: Transform, tracks: &[Track], frame: u64) -> Transform {
    for track in tracks {
        let value = track.evaluate(frame);
        match track.property {
            Property::X => transform.x = value,
            Property::Y => transform.y = value,
            Property::ScaleX => transform.scale_x = value,
            Property::ScaleY => transform.scale_y = value,
            Property::RotationDegrees => transform.rotation_degrees = value,
            Property::Opacity => transform.opacity = value.clamp(0.0, 1.0),
        }
    }
    transform
}

/// Conservative separable Gaussian cost: two passes, each with 2*ceil(3*sigma)+1 taps.
pub fn gaussian_filter_work(width: u32, height: u32, sigma: f64) -> Option<u64> {
    if width == 0 || height == 0 || !sigma.is_finite() || !(0.0..=64.0).contains(&sigma) {
        return None;
    }
    if sigma == 0.0 {
        return Some(0);
    }
    let taps = 2 * (3.0 * sigma).ceil() as u64 + 1;
    u64::from(width)
        .checked_mul(u64::from(height))?
        .checked_mul(taps)?
        .checked_mul(2)
}
