//! Optional layer-local depth output. Values are projected NDC, not linear distance.
use super::*;
use crate::scene3d::prepare::PreparedMotion3d;
use std::io::Write;

/// Additional layer-local EXR outputs share the same per-sample visibility decisions.
#[derive(Debug, Clone, Copy, Default)]
pub struct DepthOutputs3d {
    pub object_ids: bool,
    pub view_normals: bool,
    pub emission: bool,
    /// One-based authored receiver index whose directional shadow matte is requested.
    pub shadow_catcher: Option<std::num::NonZeroU32>,
}

impl DepthOutputs3d {
    /// Conservative per-sample work for the additional requested AOVs.
    pub fn resolve_work(self, sample_pixels: u64) -> u64 {
        // Each covered sample reads and accumulates three weighted emission channels.
        let channels = 10 * u64::from(self.emission) + 5 * u64::from(self.shadow_catcher.is_some());
        sample_pixels.saturating_mul(channels)
    }
}

/// Per-pixel nearest covered NDC depth and number of covered spatial samples.
/// An uncovered pixel has depth 1 and zero coverage; a covered far-plane pixel
/// remains distinguishable because its coverage is nonzero.
#[derive(Debug)]
pub struct CpuDepth3d {
    size: [u32; 2],
    depth_ndc: Vec<f32>,
    coverage: Vec<u8>,
    sample_count: u8,
    object_ids: Option<Vec<u32>>,
    view_normals: Option<Vec<[f32; 3]>>,
    motion: Option<Vec<[f32; 2]>>,
    emission: Option<Vec<[f32; 3]>>,
    shadow_catcher: Option<Vec<f32>>,
}

impl CpuDepth3d {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn depth_ndc(&self) -> &[f32] {
        &self.depth_ndc
    }
    pub fn coverage(&self) -> &[u8] {
        &self.coverage
    }
    pub fn sample_count(&self) -> u8 {
        self.sample_count
    }
    /// One-based source object index at the nearest covered sample; zero is background.
    pub fn object_ids(&self) -> Option<&[u32]> {
        self.object_ids.as_deref()
    }

    /// Camera-space normals of the nearest covered sample, or zero for background/degenerate normals.
    pub fn view_normals(&self) -> Option<&[[f32; 3]]> {
        self.view_normals.as_deref()
    }

    /// Forward displacement in layer-local pixels at the nearest visible sample.
    pub fn motion(&self) -> Option<&[[f32; 2]]> {
        self.motion.as_deref()
    }

    /// Linear emitted RGB, spatially averaged with zero contributions from uncovered samples.
    pub fn emission(&self) -> Option<&[[f32; 3]]> {
        self.emission.as_deref()
    }

    /// Fraction of incident directional visibility lost on the selected visible receiver.
    pub fn shadow_catcher(&self) -> Option<&[f32]> {
        self.shadow_catcher.as_deref()
    }

    /// Write grayscale+alpha 16-bit PNG without color transfer metadata.
    /// Gray is nearest NDC depth in [0,1], alpha is covered samples / total.
    /// Projection parameters are necessary to reconstruct view-space distance.
    pub fn write_png<W: Write>(&self, writer: W) -> Result<(), String> {
        let mut encoder = png::Encoder::new(writer, self.size[0], self.size[1]);
        encoder.set_color(png::ColorType::GrayscaleAlpha);
        encoder.set_depth(png::BitDepth::Sixteen);
        let mut png = encoder.write_header().map_err(|e| e.to_string())?;
        let mut stream = png.stream_writer().map_err(|e| e.to_string())?;
        let row_bytes = (self.size[0] as usize)
            .checked_mul(4)
            .ok_or("row size overflow")?;
        let mut row = Vec::new();
        row.try_reserve_exact(row_bytes)
            .map_err(|e| e.to_string())?;
        let width = self.size[0] as usize;
        for (depth, coverage) in self
            .depth_ndc
            .chunks_exact(width)
            .zip(self.coverage.chunks_exact(width))
        {
            row.clear();
            for (&d, &c) in depth.iter().zip(coverage) {
                // PNG 16-bit samples are always big endian, including alpha.
                let gray = (d.clamp(0.0, 1.0) * 65535.0).round() as u16;
                let alpha = ((u32::from(c) * 65535 + u32::from(self.sample_count) / 2)
                    / u32::from(self.sample_count)) as u16;
                row.extend_from_slice(&gray.to_be_bytes());
                row.extend_from_slice(&alpha.to_be_bytes());
            }
            stream.write_all(&row).map_err(|e| e.to_string())?;
        }
        stream.finish().map_err(|e| e.to_string())?;
        png.finish().map_err(|e| e.to_string())
    }
}

impl CpuViewport3d {
    /// Render a depth AOV in the native viewport, independently of 2D composition.
    /// Reject blended draws since the beauty path does not write their depth.
    pub fn render_depth(prepared: &PreparedScene3d, headroom_bytes: u64) -> Result3d<CpuDepth3d> {
        Self::render_depth_outputs(prepared, headroom_bytes, DepthOutputs3d::default())
    }

    pub fn render_depth_with_object_ids(
        prepared: &PreparedScene3d,
        headroom_bytes: u64,
    ) -> Result3d<CpuDepth3d> {
        Self::render_depth_outputs(
            prepared,
            headroom_bytes,
            DepthOutputs3d {
                object_ids: true,
                ..Default::default()
            },
        )
    }

    pub fn render_depth_with_normals(
        prepared: &PreparedScene3d,
        headroom_bytes: u64,
        object_ids: bool,
    ) -> Result3d<CpuDepth3d> {
        Self::render_depth_outputs(
            prepared,
            headroom_bytes,
            DepthOutputs3d {
                object_ids,
                view_normals: true,
                ..Default::default()
            },
        )
    }

    pub fn render_depth_outputs(
        prepared: &PreparedScene3d,
        headroom_bytes: u64,
        outputs: DepthOutputs3d,
    ) -> Result3d<CpuDepth3d> {
        Self::render_depth_internal::<14>(prepared, headroom_bytes, outputs, None, None)
    }

    /// Conservative cost for interpolating next-frame clip coordinates and resolving motion.
    pub fn motion_resolve_work(prepared: &PreparedScene3d) -> u64 {
        prepared
            .stats()
            .color_candidate_samples
            .saturating_mul(48)
            .saturating_add(prepared.stats().native_sample_pixels.saturating_mul(2))
    }

    /// Resolve visible-surface motion from a sidecar prepared for the same current scene.
    pub fn render_depth_motion(
        prepared: &PreparedScene3d,
        headroom_bytes: u64,
        outputs: DepthOutputs3d,
        motion: &PreparedMotion3d,
    ) -> Result3d<CpuDepth3d> {
        Self::render_depth_internal::<24>(prepared, headroom_bytes, outputs, None, Some(motion))
    }

    // Reuse beauty preparation, texture snapshot validation and sampling for AOV normals.
    #[cfg(test)]
    pub(crate) fn render_textured_depth(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        headroom_bytes: u64,
        remaining_texture_work: u64,
        outputs: DepthOutputs3d,
    ) -> Result3d<CpuDepth3d> {
        Self::render_textured_depth_motion(
            prepared,
            bindings,
            textures,
            inputs,
            headroom_bytes,
            remaining_texture_work,
            (outputs, None),
        )
    }

    #[cfg(any(test, not(feature = "experimental-native3d-mip-cpu")))]
    pub(crate) fn render_textured_depth_motion(
        prepared: &UvPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &[BoundOpaqueTexture3d],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        headroom_bytes: u64,
        remaining_texture_work: u64,
        request: (DepthOutputs3d, Option<&PreparedMotion3d>),
    ) -> Result3d<CpuDepth3d> {
        let (outputs, motion) = request;
        let work = Self::textured_work(prepared, bindings, textures, inputs)?;
        if work > remaining_texture_work {
            return Err(CpuExecutionError3d::Budget);
        }
        Self::validate_textures(prepared, bindings, textures, inputs)?;
        let input = Some(TexturedInputs3d {
            prepared,
            textures,
            filtered: None,
        });
        if motion.is_some() {
            Self::render_depth_internal::<24>(
                prepared.scene(),
                headroom_bytes,
                outputs,
                input,
                motion,
            )
        } else if bindings.normal_maps.is_empty() {
            Self::render_depth_internal::<16>(
                prepared.scene(),
                headroom_bytes,
                outputs,
                input,
                None,
            )
        } else {
            Self::render_depth_internal::<20>(
                prepared.scene(),
                headroom_bytes,
                outputs,
                input,
                None,
            )
        }
    }

    #[cfg(all(test, feature = "experimental-native3d-mip-cpu"))]
    pub(crate) fn render_filtered_depth<'a>(
        prepared: &'a FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &'a [BoundOpaqueTexture3d],
        chains: &'a [&'a MipChain3d<'a>],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        budget: crate::scene3d::prepare::PreparationBudget3d,
        outputs: DepthOutputs3d,
    ) -> Result3d<CpuDepth3d> {
        Self::render_filtered_depth_motion(
            prepared,
            bindings,
            textures,
            chains,
            inputs,
            budget,
            (outputs, None),
        )
    }

    #[cfg(feature = "experimental-native3d-mip-cpu")]
    pub(crate) fn render_filtered_depth_motion<'a>(
        prepared: &'a FootprintPreparedScene3d,
        bindings: &TextureBindings3d,
        textures: &'a [BoundOpaqueTexture3d],
        chains: &'a [&'a MipChain3d<'a>],
        inputs: &dyn crate::inputs::NativeTextureInputs,
        budget: crate::scene3d::prepare::PreparationBudget3d,
        request: (DepthOutputs3d, Option<&PreparedMotion3d>),
    ) -> Result3d<CpuDepth3d> {
        let (outputs, motion) = request;
        let work = Self::filtered_draw_work(prepared, bindings, textures, inputs)?;
        if work > budget.remaining_model_work {
            return Err(CpuExecutionError3d::Budget);
        }
        Self::validate_filtered_inputs(
            prepared,
            bindings,
            textures,
            chains,
            inputs,
            budget.remaining_model_work,
        )?;
        let uv = prepared.uv();
        let input = Some(TexturedInputs3d {
            prepared: uv,
            textures,
            filtered: Some(FilteredInputs3d { prepared, chains }),
        });
        if motion.is_some() {
            Self::render_depth_internal::<24>(
                uv.scene(),
                budget.remaining_bytes,
                outputs,
                input,
                motion,
            )
        } else if bindings.normal_maps.is_empty() {
            Self::render_depth_internal::<16>(
                uv.scene(),
                budget.remaining_bytes,
                outputs,
                input,
                None,
            )
        } else {
            Self::render_depth_internal::<20>(
                uv.scene(),
                budget.remaining_bytes,
                outputs,
                input,
                None,
            )
        }
    }

    fn render_depth_internal<const N: usize>(
        prepared: &PreparedScene3d,
        headroom_bytes: u64,
        outputs: DepthOutputs3d,
        textured: Option<TexturedInputs3d<'_>>,
        motion: Option<&PreparedMotion3d>,
    ) -> Result3d<CpuDepth3d> {
        // Lens coverage is not a single-view depth AOV; require a pinhole camera.
        if prepared.has_depth_of_field() {
            return Err(CpuExecutionError3d::Input(
                "depth AOV requires a pinhole camera",
            ));
        }
        // A matching vertex count alone cannot prove correspondence between two scenes.
        if motion.is_some_and(|sidecar| !sidecar.matches(prepared)) {
            return Err(CpuExecutionError3d::Input("motion sidecar scene mismatch"));
        }
        let layout = Self::layout(prepared, headroom_bytes)?;
        let extra_work = outputs.resolve_work(prepared.stats().native_sample_pixels);
        let motion_work = if motion.is_some() {
            Self::motion_resolve_work(prepared)
        } else {
            0
        };
        if add(add(prepared.stats().model_work, extra_work)?, motion_work)? > MAX_NATIVE_WORK {
            return Err(CpuExecutionError3d::Budget);
        }
        if prepared
            .camera_passes()
            .iter()
            .flat_map(|p| p.draws())
            .any(|d| d.material.alpha == SurfaceAlpha3d::Blend)
        {
            return Err(CpuExecutionError3d::Input(
                "depth AOV does not support blended materials",
            ));
        }
        let limit = headroom_bytes.min(MAX_OWNED_BYTES);
        let mut owned = add(layout.base, size_of::<CpuDepth3d>() as u64)?;
        let mut peak = owned;
        let mut color = allocate(layout.pixels, [0.0; 4], &mut owned, &mut peak, limit)?;
        let mut depth = allocate(layout.pixels, 1.0_f32, &mut owned, &mut peak, limit)?;
        let mut coverage = allocate(layout.pixels, 0_u8, &mut owned, &mut peak, limit)?;
        let mut nearest = allocate(layout.pixels, 1.0_f32, &mut owned, &mut peak, limit)?;
        let mut samples = allocate(layout.pixels, 0_u8, &mut owned, &mut peak, limit)?;
        let mut object_plane = if outputs.object_ids {
            Some(allocate(
                layout.pixels,
                0_u32,
                &mut owned,
                &mut peak,
                limit,
            )?)
        } else {
            None
        };
        let mut pass_ids = if outputs.object_ids {
            Some(allocate(
                layout.pixels,
                0_u32,
                &mut owned,
                &mut peak,
                limit,
            )?)
        } else {
            None
        };
        // Both output and transient sample planes are explicitly budgeted.
        let mut normal_plane = if outputs.view_normals {
            Some(allocate(
                layout.pixels,
                [0.0_f32; 3],
                &mut owned,
                &mut peak,
                limit,
            )?)
        } else {
            None
        };
        let mut pass_normals = if outputs.view_normals {
            Some(allocate(
                layout.pixels,
                [0.0_f32; 3],
                &mut owned,
                &mut peak,
                limit,
            )?)
        } else {
            None
        };
        // Keep the winning subpixel and resolved per-pixel motion separately.
        let mut motion_plane = if motion.is_some() {
            Some(allocate(
                layout.pixels,
                [0.0_f32; 2],
                &mut owned,
                &mut peak,
                limit,
            )?)
        } else {
            None
        };
        let mut pass_motion = if motion.is_some() {
            Some(allocate(
                layout.pixels,
                [0.0_f32; 2],
                &mut owned,
                &mut peak,
                limit,
            )?)
        } else {
            None
        };
        let mut emission = if outputs.emission {
            Some(allocate(
                layout.pixels,
                [0.0_f32; 3],
                &mut owned,
                &mut peak,
                limit,
            )?)
        } else {
            None
        };
        let mut shadow_catcher = if outputs.shadow_catcher.is_some() {
            Some(allocate(
                layout.pixels,
                0.0_f32,
                &mut owned,
                &mut peak,
                limit,
            )?)
        } else {
            None
        };
        let mut shadow_depth =
            allocate(layout.shadow_pixels, 1.0_f32, &mut owned, &mut peak, limit)?;
        let mut stats = CpuExecutionStats3d::default();
        if let (Some(config), Some(pass)) = (layout.shadow, prepared.shadow_pass()) {
            render_shadow(pass, config.resolution, &mut shadow_depth, &mut stats)?;
        }
        let shadow_view = layout
            .shadow
            .map(|config| {
                ShadowDepthView3d::new(
                    &shadow_depth,
                    config.resolution,
                    config.bias_ndc,
                    config.filter,
                )
            })
            .transpose()?;
        let sample_weight = 1.0 / f32::from(layout.pass_count as u8);
        for (pass_index, pass) in prepared.camera_passes().iter().enumerate() {
            color.fill(half_round(prepared.clear_linear_premultiplied()));
            depth.fill(1.0);
            coverage.fill(0);
            if let Some(ids) = pass_ids.as_mut() {
                ids.fill(0);
            }
            if let Some(normals) = pass_normals.as_mut() {
                normals.fill([0.0; 3]);
            }
            if let Some(values) = pass_motion.as_mut() {
                values.fill([0.0; 2]);
            }
            let motion_pass =
                if let (Some(sidecar), Some(values)) = (motion, pass_motion.as_deref_mut()) {
                    if sidecar.is_stationary() {
                        None
                    } else {
                        let next_clip = sidecar
                            .pass(pass_index)
                            .ok_or(CpuExecutionError3d::Input("missing motion pass"))?;
                        if next_clip.len() != pass.vertices().len() {
                            return Err(CpuExecutionError3d::Input("motion vertex count"));
                        }
                        let sample_offset = if layout.pass_count == 4 {
                            [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]][pass_index]
                        } else {
                            [0.5, 0.5]
                        };
                        Some(MotionPass3d {
                            sidecar,
                            pass_index,
                            next_clip,
                            values,
                            sample_offset,
                        })
                    }
                } else {
                    None
                };
            // Share the beauty fragment's depth and mask decision, not a second approximation.
            let texture_pass = textured
                .as_ref()
                .map(|input| input.pass(pass_index))
                .transpose()?;
            render_camera::<N>(
                prepared,
                pass,
                RasterTargets {
                    color: &mut color,
                    depth: &mut depth,
                    coverage: Some(&mut coverage),
                    object_ids: pass_ids.as_deref_mut(),
                    view_normals: pass_normals.as_deref_mut(),
                    motion: motion_pass,
                    capture_emission: outputs.emission,
                    shadow_catcher: outputs.shadow_catcher,
                    scene_linear: false,
                    soft_shadows: false,
                },
                shadow_view.as_ref(),
                &mut stats,
                texture_pass,
            )?;
            for index in 0..layout.pixels {
                if coverage[index] != 0 {
                    // Across spatial samples, an exact depth tie goes to the later sample.
                    if samples[index] == 0 || depth[index] <= nearest[index] {
                        nearest[index] = depth[index];
                        if let (Some(out), Some(sample)) = (&mut object_plane, &pass_ids) {
                            out[index] = sample[index];
                        }
                        if let (Some(out), Some(sample)) = (&mut normal_plane, &pass_normals) {
                            out[index] = sample[index];
                        }
                        if let (Some(out), Some(sample)) = (&mut motion_plane, &pass_motion) {
                            out[index] = sample[index];
                        }
                    }
                    // Emission is a radiance pass. Every visible subpixel contributes,
                    // even when another subpixel resolves to a different depth or object.
                    if let Some(out) = emission.as_mut() {
                        for (sum, value) in out[index].iter_mut().zip(color[index]) {
                            *sum += value * sample_weight;
                        }
                    }
                    if let Some(matte) = &mut shadow_catcher {
                        // The sample alpha scratch lane holds visible light transmission.
                        matte[index] += (1.0 - color[index][3]) * sample_weight;
                    }
                    samples[index] += 1;
                }
            }
        }
        Ok(CpuDepth3d {
            size: layout.size,
            depth_ndc: nearest,
            coverage: samples,
            sample_count: layout.pass_count as u8,
            object_ids: object_plane,
            view_normals: normal_plane,
            motion: motion_plane,
            emission,
            shadow_catcher,
        })
    }
}
