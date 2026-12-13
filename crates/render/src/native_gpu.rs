// One API policy for the renderer, Cinema and native numerical probes.
use wgpu::{Backends, DeviceType};

fn requested(name: Option<&str>, available: Backends) -> Backends {
    available
        & match name {
            Some("metal") => Backends::METAL,
            Some("dx12") => Backends::DX12,
            Some("vulkan") => Backends::VULKAN,
            Some("auto") | None => Backends::all(),
            _ => Backends::empty(),
        }
}

// Vendor pinning is opt-in. Keep the driver order and capability checks
// within the requested family, even on machines with multiple graphics APIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Vendor {
    Auto,
    Nvidia,
    Amd,
    Intel,
    Apple,
}

impl Vendor {
    fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None | Some("auto") => Ok(Self::Auto),
            Some("nvidia") => Ok(Self::Nvidia),
            Some("amd") => Ok(Self::Amd),
            Some("intel") => Ok(Self::Intel),
            Some("apple") => Ok(Self::Apple),
            _ => Err("RVE_GPU_VENDOR expects auto, nvidia, amd, intel or apple".into()),
        }
    }

    fn accepts(self, id: u32, backend: wgpu::Backend, name: &str, kind: DeviceType) -> bool {
        if self == Self::Auto {
            return true;
        }
        if kind == DeviceType::Cpu {
            return false;
        }
        match self {
            Self::Nvidia => id == 0x10de,
            Self::Amd => matches!(id, 0x1002 | 0x1022),
            Self::Intel => id == 0x8086,
            // Metal on Apple silicon can report vendor zero. Do not mistake
            // a discrete AMD Metal device for the integrated Apple adapter.
            Self::Apple => {
                id == 0x106b
                    || (id == 0 && backend == wgpu::Backend::Metal && name.starts_with("Apple "))
            }
            Self::Auto => true,
        }
    }
}

fn rank(kind: DeviceType) -> u8 {
    match kind {
        DeviceType::DiscreteGpu => 0,
        DeviceType::IntegratedGpu => 1,
        DeviceType::VirtualGpu => 2,
        DeviceType::Other => 3,
        DeviceType::Cpu => 4,
    }
}

// Stable ordering keeps the driver's preference among equally ranked devices.
// A failed device or pipeline only disqualifies this adapter for this attempt.
fn choose<A, T>(
    mut candidates: Vec<(DeviceType, A)>,
    allow_cpu: bool,
    mut create: impl FnMut(A) -> Result<T, String>,
) -> Result<T, String> {
    candidates.sort_by_key(|(kind, _)| rank(*kind));
    let mut errors = Vec::new();
    for (kind, adapter) in candidates {
        if !allow_cpu && kind == DeviceType::Cpu {
            continue;
        }
        match create(adapter) {
            Ok(value) => return Ok(value),
            Err(error) => errors.push(error),
        }
    }
    if errors.is_empty() {
        Err("no eligible native GPU adapter".into())
    } else {
        Err(errors.join("; "))
    }
}

pub(crate) fn open<T>(
    allow_cpu: bool,
    mut create: impl FnMut(wgpu::Adapter) -> Result<T, String>,
) -> Result<T, String> {
    let platform = if cfg!(target_os = "macos") {
        Backends::METAL
    } else if cfg!(target_os = "windows") {
        Backends::DX12 | Backends::VULKAN
    } else {
        Backends::VULKAN
    };
    let backends = requested(
        std::env::var("RVE_GPU_BACKEND").ok().as_deref(),
        platform & wgpu::Instance::enabled_backend_features(),
    );
    if backends.is_empty() {
        return Err("no native GPU backend compiled for target or API selection".into());
    }
    let vendor_name = std::env::var_os("RVE_GPU_VENDOR");
    let vendor = Vendor::parse(vendor_name.as_ref().map(|v| v.to_str().unwrap_or("")))?;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends;
    let instance = wgpu::Instance::new(desc);
    let devices = pollster::block_on(instance.enumerate_adapters(backends))
        .into_iter()
        .filter_map(|adapter| {
            let info = adapter.get_info();
            vendor
                .accepts(info.vendor, info.backend, &info.name, info.device_type)
                .then_some((info.device_type, adapter))
        })
        .collect::<Vec<_>>();
    if devices.is_empty() && vendor != Vendor::Auto {
        return Err(format!("no {vendor:?} GPU available for {backends:?}"));
    }
    choose(devices, allow_cpu, |adapter| {
        let info = adapter.get_info();
        create(adapter).map_err(|reason| format!("{} ({:?}): {reason}", info.name, info.backend))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_pin_keeps_backend_and_hardware_constraints() {
        use DeviceType::*;
        use wgpu::Backend::*;
        let devices = [
            ("nvidia", 0x10de, Vulkan, "RTX"),
            ("amd", 0x1002, Metal, "Radeon"),
            ("amd", 0x1022, Dx12, "AMD"),
            ("intel", 0x8086, Dx12, "Arc"),
            ("apple", 0x106b, Metal, "Apple GPU"),
            ("apple", 0, Metal, "Apple M4"),
        ];
        for (label, _, _, _) in devices {
            let filter = Vendor::parse(Some(label)).unwrap();
            for (expected, id, backend, name) in devices {
                assert_eq!(
                    filter.accepts(id, backend, name, IntegratedGpu),
                    label == expected
                );
                assert!(!filter.accepts(id, backend, name, Cpu));
            }
            assert!(!filter.accepts(0, Vulkan, "Apple M4", VirtualGpu));
            assert!(!filter.accepts(0, Metal, "Unknown", Other));
        }
        for option in [None, Some("auto")] {
            assert!(
                Vendor::parse(option)
                    .unwrap()
                    .accepts(0, Vulkan, "software", Cpu)
            );
        }
        assert!(Vendor::parse(Some("invalid")).is_err());
    }

    #[test]
    fn explicit_api_never_escapes_the_available_set() {
        let api = [
            ("dx12", Backends::DX12),
            ("vulkan", Backends::VULKAN),
            ("metal", Backends::METAL),
        ];
        for mask in 0..8 {
            let mut available = Backends::empty();
            for (i, (_, flag)) in api.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    available |= *flag;
                }
            }
            for (name, flag) in api {
                assert_eq!(requested(Some(name), available), available & flag);
            }
            assert_eq!(requested(None, available), available);
            assert_eq!(requested(Some("auto"), available), available);
            assert!(requested(Some("unknown"), available).is_empty());
        }
    }

    #[test]
    fn mixed_devices_try_only_eligible_candidates_until_success() {
        use DeviceType::*;
        // Two APIs can expose one discrete GPU. Rejecting one does not eliminate the other.
        let devices = [
            (Cpu, 0),
            (IntegratedGpu, 1),
            (DiscreteGpu, 2),
            (VirtualGpu, 3),
            (DiscreteGpu, 4),
            (Other, 5),
        ];
        for mask in 0..64u32 {
            for allow_cpu in [false, true] {
                let mut attempted = Vec::new();
                let result = choose(devices.to_vec(), allow_cpu, |id| {
                    attempted.push(id);
                    if mask & (1u32 << id) != 0 {
                        Ok(id)
                    } else {
                        Err(format!("rejected {id}"))
                    }
                });
                let order = &[2, 4, 1, 3, 5, 0][..if allow_cpu { 6 } else { 5 }];
                let first = order.iter().position(|id| mask & (1u32 << id) != 0);
                assert_eq!(result.ok(), first.map(|i| order[i]));
                assert_eq!(attempted, &order[..first.map_or(order.len(), |i| i + 1)]);
            }
        }
    }
}
