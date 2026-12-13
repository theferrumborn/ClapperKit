//! Narrow consent boundary for the pinned experimental wgpu ray-query API.
//! Keep the token private so it cannot authorize unrelated experimental APIs.

/// Request a query-capable device only on adapters with usable traversal limits.
pub async fn request(
    adapter: &wgpu::Adapter,
    timestamps: bool,
    native_product: bool,
) -> Result<(wgpu::Device, wgpu::Queue), String> {
    let limits = adapter.limits();
    let mut features = wgpu::Features::EXPERIMENTAL_RAY_QUERY;
    if !adapter.features().contains(features)
        || limits.max_blas_geometry_count == 0
        || limits.max_tlas_instance_count == 0
        || limits.max_blas_primitive_count == 0
        || limits.max_acceleration_structures_per_shader_stage == 0
    {
        return Err("adapter has no usable ray query support".into());
    }
    if native_product {
        features |= adapter.features() & wgpu::Features::SHADER_INT64;
    }
    if timestamps {
        features |= wgpu::Features::TIMESTAMP_QUERY;
    }
    // SAFETY: We acknowledge possible undefined behavior in wgpu's experimental
    // implementation and agree to report bugs. This pinned descriptor requests
    // only ray queries plus optional stable timestamps and integer math. Never expose the token.
    let consent = unsafe { wgpu::ExperimentalFeatures::enabled() };
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            experimental_features: consent,
            required_features: features,
            required_limits: limits,
            ..Default::default()
        })
        .await
        .map_err(|e| e.to_string())
}
