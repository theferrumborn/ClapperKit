//! Native layer AOV preparation using the same captured texture owner as beauty rendering.

use super::{
    cpu::{CpuDepth3d, CpuViewport3d, DepthOutputs3d},
    prepare::{PreparationBudget3d, PreparedMotion3d},
    prepared_texture::PreparedTextureOwner3d,
};
use crate::{Backend, NativeModelTextures, RenderError, Renderer, inputs::NativeTextureInputs};
use rve_scene::{Scene, scene3d_eval::EvaluatedSceneState3d, texture3d::TextureBindings3d};

/// The bindings and PNG namespace used to resolve a layer's shading normals.
#[derive(Clone, Copy)]
pub enum NormalMapSource3d<'a> {
    Project(&'a TextureBindings3d),
    Linked {
        textures: &'a NativeModelTextures,
        identity: blake3::Hash,
    },
}

impl<'a> NormalMapSource3d<'a> {
    pub fn bindings(self) -> &'a TextureBindings3d {
        match self {
            Self::Project(bindings) => bindings,
            Self::Linked { textures, .. } => &textures.bindings,
        }
    }
}

impl Renderer {
    // Reserve decoded pixels and peak scratch before either output path mutates the cache.
    fn native_textured_preparation_budget(
        &self,
        source: NormalMapSource3d<'_>,
        budget: PreparationBudget3d,
        total_bytes: u64,
    ) -> Result<PreparationBudget3d, RenderError> {
        let bindings = source.bindings();
        let scope = match source {
            NormalMapSource3d::Project(_) => None,
            NormalMapSource3d::Linked { textures, identity } => Some((textures, identity)),
        };
        if bindings.materials.len() > 128
            || bindings.metallic_roughness.len() > 128
            || bindings.emissive.len() > 128
            || bindings.normal_maps.len() > 128
        {
            return Err(RenderError::ResourceLimit("textured AOV binding count"));
        }
        let snapshot = scope.map_or(&self.inputs.asset_bytes, |(scope, _)| &scope.bytes);
        let namespace = scope.map(|(_, identity)| identity);
        let mut nominal_pixels = 0_u64;
        let mut decoder_peak = 0_u64;
        for (index, binding) in bindings.all_material_bindings().enumerate() {
            if binding.asset.is_empty() || binding.asset.len() > 128 {
                return Err(RenderError::Validation(
                    "invalid textured AOV asset ID".into(),
                ));
            }
            let bytes = snapshot.get(&binding.asset).ok_or_else(|| {
                RenderError::InputSnapshot(format!("missing asset {}", binding.asset))
            })?;
            let pixels = super::texture::texture_png_pixel_count(bytes)?;
            // Reserve a distinct image for every role, even when handles share a cache entry.
            let image = pixels
                .checked_mul(std::mem::size_of::<[f32; 4]>() as u64)
                .and_then(|n| {
                    n.checked_add(std::mem::size_of::<crate::paint::LinearImage>() as u64)
                })
                .and_then(|n| n.checked_add((2 * std::mem::size_of::<usize>()) as u64))
                .ok_or(RenderError::ResourceLimit("textured AOV texture bytes"))?;
            nominal_pixels = nominal_pixels
                .checked_add(image)
                .ok_or(RenderError::ResourceLimit("textured AOV texture bytes"))?;
            // Existing cache hints reserve the decoder's bounded scratch on a miss.
            let decoder_bytes = if bindings.is_linear_data_slot(index) {
                self.asset_cache.native_data_png_decode_bytes(
                    &binding.asset,
                    namespace,
                    Some(bytes.as_ref()),
                )
            } else if bindings.is_emissive_slot(index) {
                self.asset_cache.native_emissive_png_decode_bytes(
                    &binding.asset,
                    namespace,
                    Some(bytes.as_ref()),
                )
            } else {
                self.asset_cache.native_png_decode_bytes(
                    &binding.asset,
                    namespace,
                    Some(bytes.as_ref()),
                )
            };
            decoder_peak = decoder_peak.max(decoder_bytes.unwrap_or(0) as u64);
        }
        // Every pinned image and peak transient decode coexist with prepared geometry.
        let preparation_room = total_bytes
            .checked_sub(nominal_pixels)
            .and_then(|n| n.checked_sub(decoder_peak))
            .ok_or(RenderError::ResourceLimit(
                "textured AOV texture preparation bytes",
            ))?;
        let budget = PreparationBudget3d {
            remaining_bytes: budget.remaining_bytes.min(preparation_room),
            remaining_model_work: budget.remaining_model_work,
        };
        Ok(budget)
    }

    /// Render a layer in linear light, retaining HDR values and premultiplied alpha.
    ///
    /// The caller charges the evaluated state, captured inputs and output encoding.
    /// Texture pixels, environment preparation and viewport allocations are charged here.
    pub fn render_textured_native3d_scene_linear(
        &mut self,
        root: &Scene,
        state: &EvaluatedSceneState3d<'_>,
        source: NormalMapSource3d<'_>,
        budget: PreparationBudget3d,
        total_bytes: u64,
    ) -> Result<(CpuViewport3d, u64), RenderError> {
        if self.backend() != Backend::Cpu {
            // The GPU HDR texture pipeline must accept this exact texture/mip configuration.
            // Until then an explicit GPU selection cannot silently switch renderers.
            return Err(RenderError::UnsupportedContent(
                "GPU scene-linear textured layers",
            ));
        }
        let bindings = source.bindings();
        let scope = match source {
            NormalMapSource3d::Project(_) => None,
            NormalMapSource3d::Linked { textures, identity } => Some((textures, identity)),
        };
        let budget = self.native_textured_preparation_budget(source, budget, total_bytes)?;
        #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
        let owner = PreparedTextureOwner3d::prepare_maybe_scoped(
            self, root, state, bindings, budget, scope,
        )?;
        #[cfg(feature = "experimental-native3d-mip-cpu")]
        let owner = PreparedTextureOwner3d::prepare_filtered_maybe_scoped(
            self, root, state, bindings, budget, scope,
        )?;
        let inputs: &dyn NativeTextureInputs = scope
            .map_or(&self.inputs as &dyn NativeTextureInputs, |(scope, _)| {
                scope as &dyn NativeTextureInputs
            });
        // Decoded cache entries stay pinned beside the owner and viewport.
        let decoded_bytes = owner.textures().iter().try_fold(0_u64, |sum, texture| {
            sum.checked_add(
                texture
                    .texture()
                    .retained_image_bytes()
                    .ok_or(RenderError::ResourceLimit("textured scene-linear bytes"))?,
            )
            .ok_or(RenderError::ResourceLimit("textured scene-linear bytes"))
        })?;
        let available = total_bytes
            .checked_sub(decoded_bytes)
            .ok_or(RenderError::ResourceLimit("textured scene-linear bytes"))?;

        #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
        {
            let work =
                CpuViewport3d::textured_work(owner.geometry(), bindings, owner.textures(), inputs)
                    .map_err(|error| RenderError::Validation(error.to_string()))?;
            // Admission and draw each validate the bindings and source snapshots.
            let combined_work = owner
                .model_work()
                .checked_add(
                    work.checked_mul(2)
                        .ok_or(RenderError::ResourceLimit("textured scene-linear work"))?,
                )
                .ok_or(RenderError::ResourceLimit("textured scene-linear work"))?;
            if combined_work > budget.remaining_model_work {
                return Err(RenderError::ResourceLimit("textured scene-linear work"));
            }
            let room =
                available
                    .checked_sub(owner.peak_bytes())
                    .ok_or(RenderError::ResourceLimit(
                        "textured scene-linear preparation bytes",
                    ))?;
            CpuViewport3d::render_textured_scene_linear(
                owner.geometry(),
                bindings,
                owner.textures(),
                inputs,
                room,
                work,
            )
            .map(|viewport| (viewport, combined_work))
            .map_err(|error| RenderError::Validation(error.to_string()))
        }
        #[cfg(feature = "experimental-native3d-mip-cpu")]
        {
            let admission = owner.preflight_cpu_filtered(
                bindings,
                inputs,
                budget,
                available,
                budget.remaining_model_work,
            )?;
            let (result, _) =
                owner.with_mip_chains(budget, |geometry, textures, chains, receipt| {
                    let room = available
                        .checked_sub(receipt.peak_bytes)
                        .ok_or(super::cpu::CpuExecutionError3d::Budget)?;
                    CpuViewport3d::render_filtered_scene_linear(
                        geometry,
                        bindings,
                        textures,
                        chains,
                        inputs,
                        room,
                        admission.draw_work,
                    )
                })?;
            result
                .map(|viewport| (viewport, admission.total_work))
                .map_err(|error| RenderError::Validation(error.to_string()))
        }
    }

    /// Render depth, object IDs and sampled shading normals for a textured native layer.
    ///
    /// The caller charges the evaluated state, captured inputs and encoded output separately.
    /// A model-local scope carries its own immutable declarations and captured bytes.
    pub fn render_textured_native3d_normals(
        &mut self,
        root: &Scene,
        state: &EvaluatedSceneState3d<'_>,
        source: NormalMapSource3d,
        budget: PreparationBudget3d,
        total_bytes: u64,
        object_ids: bool,
    ) -> Result<CpuDepth3d, RenderError> {
        self.render_textured_native3d_outputs(
            root,
            state,
            source,
            budget,
            total_bytes,
            DepthOutputs3d {
                object_ids,
                view_normals: true,
                ..Default::default()
            },
        )
    }

    /// Resolve only the requested layer-local outputs, using the beauty texture namespace and sampling policy.
    pub fn render_textured_native3d_outputs(
        &mut self,
        root: &Scene,
        state: &EvaluatedSceneState3d<'_>,
        source: NormalMapSource3d,
        budget: PreparationBudget3d,
        total_bytes: u64,
        outputs: DepthOutputs3d,
    ) -> Result<CpuDepth3d, RenderError> {
        self.render_textured_layer_aovs(root, (state, None), source, budget, total_bytes, outputs)
    }

    /// Export the current visible surface with its forward displacement to the next owner frame.
    pub fn render_textured_native3d_motion(
        &mut self,
        root: &Scene,
        frames: (&EvaluatedSceneState3d<'_>, &EvaluatedSceneState3d<'_>),
        source: NormalMapSource3d,
        budget: PreparationBudget3d,
        total_bytes: u64,
        outputs: DepthOutputs3d,
    ) -> Result<CpuDepth3d, RenderError> {
        self.render_textured_layer_aovs(
            root,
            (frames.0, Some(frames.1)),
            source,
            budget,
            total_bytes,
            outputs,
        )
    }

    fn render_textured_layer_aovs(
        &mut self,
        root: &Scene,
        (state, next): (
            &EvaluatedSceneState3d<'_>,
            Option<&EvaluatedSceneState3d<'_>>,
        ),
        source: NormalMapSource3d,
        budget: PreparationBudget3d,
        total_bytes: u64,
        outputs: DepthOutputs3d,
    ) -> Result<CpuDepth3d, RenderError> {
        if self.backend() != Backend::Cpu {
            return Err(RenderError::Validation(
                "native textured AOV requires CPU".into(),
            ));
        }
        let native = state.source();
        let sample_pixels = u64::from(native.width)
            .saturating_mul(u64::from(native.height))
            .saturating_mul(native.samples.count());
        // Texture preparation, sampling and emission resolution share one work allowance.
        let budget = PreparationBudget3d {
            remaining_model_work: budget
                .remaining_model_work
                .checked_sub(outputs.resolve_work(sample_pixels))
                .ok_or(RenderError::ResourceLimit("native AOV resolve work"))?,
            ..budget
        };
        let bindings = source.bindings();
        let scope = match source {
            NormalMapSource3d::Project(_) => None,
            NormalMapSource3d::Linked { textures, identity } => Some((textures, identity)),
        };
        let budget = self.native_textured_preparation_budget(source, budget, total_bytes)?;
        #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
        let owner = PreparedTextureOwner3d::prepare_maybe_scoped(
            self, root, state, bindings, budget, scope,
        )?;
        #[cfg(feature = "experimental-native3d-mip-cpu")]
        let owner = PreparedTextureOwner3d::prepare_filtered_maybe_scoped(
            self, root, state, bindings, budget, scope,
        )?;
        let inputs: &dyn NativeTextureInputs = scope
            .map_or(&self.inputs as &dyn NativeTextureInputs, |(scope, _)| {
                scope as &dyn NativeTextureInputs
            });
        // Pixel storage belongs to the renderer cache, not the preparation owner.
        // Counting repeated handles separately keeps this admission conservative.
        let decoded_bytes = owner.textures().iter().try_fold(0_u64, |sum, texture| {
            sum.checked_add(
                texture
                    .texture()
                    .retained_image_bytes()
                    .ok_or(RenderError::ResourceLimit("textured AOV texture bytes"))?,
            )
            .ok_or(RenderError::ResourceLimit("textured AOV texture bytes"))
        })?;
        let available = total_bytes
            .checked_sub(decoded_bytes)
            .ok_or(RenderError::ResourceLimit("textured AOV texture bytes"))?;

        // The current geometry and decoded images stay alive while source correspondences are built.
        let geometry = owner.geometry().scene();
        let motion = next
            .map(|next| {
                let motion_budget = PreparationBudget3d {
                    remaining_bytes: budget
                        .remaining_bytes
                        .min(available)
                        .checked_sub(owner.retained_bytes())
                        .ok_or(RenderError::ResourceLimit(
                            "textured motion preparation bytes",
                        ))?,
                    remaining_model_work: budget
                        .remaining_model_work
                        .checked_sub(owner.model_work())
                        .and_then(|room| {
                            room.checked_sub(CpuViewport3d::motion_resolve_work(geometry))
                        })
                        .ok_or(RenderError::ResourceLimit("textured motion work"))?,
                };
                PreparedMotion3d::prepare(state, next, geometry, Some(bindings), motion_budget)
                    .map_err(|cause| RenderError::Validation(cause.to_string()))
            })
            .transpose()?;
        // Mip chains, texture lookup and raster targets share what remains after motion preparation.
        let (budget, available) = if let Some(motion) = &motion {
            let retained = motion.retained_bytes();
            let budget = PreparationBudget3d {
                remaining_bytes: budget.remaining_bytes.checked_sub(retained).ok_or(
                    RenderError::ResourceLimit("textured motion preparation bytes"),
                )?,
                remaining_model_work: budget
                    .remaining_model_work
                    .checked_sub(motion.model_work())
                    .and_then(|room| room.checked_sub(CpuViewport3d::motion_resolve_work(geometry)))
                    .ok_or(RenderError::ResourceLimit("textured motion work"))?,
            };
            let available = available
                .checked_sub(retained)
                .ok_or(RenderError::ResourceLimit("textured motion AOV bytes"))?;
            (budget, available)
        } else {
            (budget, available)
        };

        #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
        {
            let work =
                CpuViewport3d::textured_work(owner.geometry(), bindings, owner.textures(), inputs)
                    .map_err(|e| RenderError::Validation(e.to_string()))?;
            // Admission scans once here and the AOV entry point scans again.
            if owner
                .model_work()
                .checked_add(
                    work.checked_mul(2)
                        .ok_or(RenderError::ResourceLimit("textured AOV work"))?,
                )
                .filter(|&n| n <= budget.remaining_model_work)
                .is_none()
            {
                return Err(RenderError::ResourceLimit("textured AOV work"));
            }
            let room = available
                .checked_sub(owner.peak_bytes())
                .ok_or(RenderError::ResourceLimit("textured AOV preparation bytes"))?;
            CpuViewport3d::render_textured_depth_motion(
                owner.geometry(),
                bindings,
                owner.textures(),
                inputs,
                room,
                work,
                (outputs, motion.as_ref()),
            )
            .map_err(|e| RenderError::Validation(e.to_string()))
        }
        #[cfg(feature = "experimental-native3d-mip-cpu")]
        {
            let admission = owner.preflight_cpu_filtered(
                bindings,
                inputs,
                budget,
                available,
                budget.remaining_model_work,
            )?;
            let (result, _) =
                owner.with_mip_chains(budget, |geometry, textures, chains, receipt| {
                    let room = available
                        .checked_sub(receipt.peak_bytes)
                        .ok_or(super::cpu::CpuExecutionError3d::Budget)?;
                    CpuViewport3d::render_filtered_depth_motion(
                        geometry,
                        bindings,
                        textures,
                        chains,
                        inputs,
                        PreparationBudget3d {
                            remaining_bytes: room,
                            remaining_model_work: admission.draw_work,
                        },
                        (outputs, motion.as_ref()),
                    )
                })?;
            result.map_err(|e| RenderError::Validation(e.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, RendererInputs};
    use rve_scene::{
        Content, FrameSample, parse_scene_bytes, scene3d::SourceLimits3d,
        scene3d_eval::sample_scene3d,
    };
    use std::sync::Arc;

    fn fixture(source: &[u8]) -> (Scene, Renderer) {
        let scene = parse_scene_bytes(include_bytes!(
            "../../../../examples/native3d-textured/scene.json"
        ))
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs
            .asset_bytes
            .insert("pattern".into(), Arc::from(source));
        let renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        (scene, renderer)
    }

    #[test]
    fn scene_linear_textures_share_scope_and_charge_budget() {
        let png = include_bytes!("../../../../examples/native3d-textured/pattern.png");
        let mut document: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../../examples/native3d-textured/scene.json"
        ))
        .unwrap();
        let native = &mut document["layers"][0]["content"]["scene"];
        native["ambient_rgb"] = serde_json::json!([0.25, 0.25, 0.25]);
        native["lights"] = serde_json::json!([{
            "id": "strong-key",
            "rotation_xyzw": [0, 0, 0, 1],
            "rotation_keys": [],
            "linear_rgb": [1, 1, 1],
            "intensity": 4.0,
            "intensity_keys": [],
            "shadow": {"type": "none"}
        }]);
        let scene = parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap();
        let Content::Scene3dTextured {
            scene: native,
            textures,
        } = &scene.layers[0].content
        else {
            panic!("expected textured native fixture");
        };
        let state = sample_scene3d(
            native,
            FrameSample::integer(0),
            scene.duration_frames,
            &SourceLimits3d::default(),
            "textured-panel",
        )
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs
            .asset_bytes
            .insert("pattern".into(), Arc::from(png.as_slice()));
        let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
        // Fail before PNG decode or cache mutation when the caller cannot afford the texture.
        let rejected = renderer.render_textured_native3d_scene_linear(
            &scene,
            &state,
            NormalMapSource3d::Project(textures),
            PreparationBudget3d::default(),
            1,
        );
        assert!(matches!(rejected, Err(RenderError::ResourceLimit(_))));
        assert!(renderer.asset_cache.is_pristine());

        let (project, work) = renderer
            .render_textured_native3d_scene_linear(
                &scene,
                &state,
                NormalMapSource3d::Project(textures),
                PreparationBudget3d::default(),
                512 * 1024 * 1024,
            )
            .unwrap();
        assert!(work > 0 && work <= PreparationBudget3d::default().remaining_model_work);
        assert!(project.peak_owned_bytes() >= project.retained_bytes());
        assert!(
            project.linear_premultiplied().iter().any(|pixel| {
                pixel[3] > 0.99 && pixel[..3].iter().any(|&channel| channel > 1.0)
            })
        );

        // A linked model resolves its own declarations and captured bytes.
        let linked = NativeModelTextures {
            bindings: Arc::clone(textures),
            declarations: scene.assets.clone(),
            bytes: inputs.asset_bytes.clone(),
        };
        // Root declarations remain part of the captured snapshot even when this
        // particular model resolves its texture from its own linked namespace.
        let mut linked_renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let (model, _) = linked_renderer
            .render_textured_native3d_scene_linear(
                &scene,
                &state,
                NormalMapSource3d::Linked {
                    textures: &linked,
                    identity: blake3::hash(b"independent-model"),
                },
                PreparationBudget3d::default(),
                512 * 1024 * 1024,
            )
            .unwrap();
        assert_eq!(project.linear_premultiplied(), model.linear_premultiplied());
    }

    #[test]
    fn caller_budget_rejects_before_png_decode_and_cache_mutation() {
        let png = include_bytes!("../../../../examples/native3d-textured/pattern.png");
        let (scene, mut renderer) = fixture(png);
        let Content::Scene3dTextured {
            scene: native,
            textures,
        } = &scene.layers[0].content
        else {
            panic!("expected textured native fixture");
        };
        let state = sample_scene3d(
            native,
            FrameSample::integer(0),
            scene.duration_frames,
            &SourceLimits3d::default(),
            "textured-panel",
        )
        .unwrap();
        assert!(renderer.asset_cache.is_pristine());
        let result = renderer.render_textured_native3d_normals(
            &scene,
            &state,
            NormalMapSource3d::Project(textures),
            PreparationBudget3d::default(),
            1,
            true,
        );
        assert!(matches!(result, Err(RenderError::ResourceLimit(_))));
        assert!(renderer.asset_cache.is_pristine());
    }

    #[test]
    fn multiple_4k_roles_are_rejected_before_decoder_or_cache() {
        let mut header =
            include_bytes!("../../../../examples/native3d-textured/pattern.png").to_vec();
        header[16..20].copy_from_slice(&4096_u32.to_be_bytes());
        header[20..24].copy_from_slice(&4096_u32.to_be_bytes());
        let (scene, mut renderer) = fixture(&header);
        let Content::Scene3dTextured {
            scene: native,
            textures,
        } = &scene.layers[0].content
        else {
            panic!("expected textured native fixture");
        };
        let mut bindings = textures.as_ref().clone();
        bindings
            .metallic_roughness
            .push(bindings.materials[0].clone());
        bindings.normal_maps.push(bindings.materials[0].clone());
        let state = sample_scene3d(
            native,
            FrameSample::integer(0),
            scene.duration_frames,
            &SourceLimits3d::default(),
            "textured-panel",
        )
        .unwrap();
        let result = renderer.render_textured_native3d_normals(
            &scene,
            &state,
            NormalMapSource3d::Project(&bindings),
            PreparationBudget3d::default(),
            512 * 1024 * 1024,
            true,
        );
        // The modified IHDR CRC is invalid, so reaching the decoder would yield Asset instead.
        assert!(matches!(result, Err(RenderError::ResourceLimit(_))));
        assert!(renderer.asset_cache.is_pristine());
    }
}
