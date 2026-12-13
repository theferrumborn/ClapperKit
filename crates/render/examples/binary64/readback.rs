#[path = "device.rs"]
mod device;
// Share one upload across the reference shader and all its negative controls.
use std::{sync::mpsc, time::Duration};
use wgpu::util::DeviceExt;
type Error = Box<dyn std::error::Error>;
type Runner<T> = Box<dyn Fn(String) -> Result<Vec<T>, Error>>;

pub fn setup<T: bytemuck::Pod>(
    op: &str,
    words: &[impl bytemuck::Pod],
) -> Result<(wgpu::Adapter, Runner<T>), Error> {
    let op = op.to_owned();
    let count = words.len();
    if count == 0 || !matches!(size_of::<T>(), 4 | 8) {
        return Err("invalid binary64 probe dimensions".into());
    }
    let (adapter, device, queue) = device::open(&format!("binary64-{op}-probe"))?;
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(&format!("binary64-{op}-cases")),
        contents: bytemuck::cast_slice(words),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (count * size_of::<T>()) as u64;
    let result = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(&format!("binary64-{op}-output")),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(&format!("binary64-{op}-readback")),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let run = move |source: String| -> Result<Vec<T>, Error> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&format!("binary64-{op}-shader")),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(&format!("binary64-{op}-pipeline")),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(&format!("binary64-{op}-bind")),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: result.as_entire_binding(),
                },
            ],
        });
        let mut commands =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups((count as u32).div_ceil(64), 1, 1);
        }
        commands.copy_buffer_to_buffer(&result, 0, &readback, 0, size);
        let submission = queue.submit([commands.finish()]);
        let (sender, receiver) = mpsc::sync_channel(1);
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |status| {
                let _ = sender.send(status);
            });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(120)),
        })?;
        receiver.recv_timeout(Duration::from_secs(1))??;
        let mapped = readback.slice(..).get_mapped_range()?;
        // WGSL writes the least significant word first on little-endian hosts.
        let output = mapped
            .chunks_exact(size_of::<T>())
            .map(bytemuck::pod_read_unaligned)
            .collect();
        drop(mapped);
        readback.unmap();
        Ok(output)
    };
    Ok((adapter, Box::new(run)))
}

// A zipped prefix alone can pass after an incomplete readback.
pub fn mismatches<T: Copy + PartialEq>(
    actual: &[T],
    expected: &[T],
    limit: usize,
    report: impl Fn(usize, T, T),
) -> usize {
    assert_eq!(actual.len(), expected.len(), "probe length mismatch");
    let mut count = 0;
    for (i, (&a, &b)) in actual.iter().zip(expected).enumerate() {
        if a != b {
            if count < limit {
                report(i, a, b);
            }
            count += 1;
        }
    }
    count
}

#[test]
#[should_panic(expected = "probe length mismatch")]
fn matching_prefix_cannot_hide_a_missing_result() {
    // The common prefix is correct, but one workgroup result is absent.
    mismatches(&[42u32; 64], &[42u32; 65], 0, |_, _, _| unreachable!());
}

#[test]
fn diagnostics_do_not_limit_the_error_count() {
    use std::cell::Cell;
    for n in 0..=65 {
        let expected = vec![0u64; n];
        let actual: Vec<_> = (0..n).map(|i| (i % 2) as u64).collect();
        for cap in [0, 1, 5, 8, 65] {
            let shown = Cell::new(0);
            let count = mismatches(&actual, &expected, cap, |i, a, b| {
                assert_eq!((i % 2, a, b), (1, 1, 0));
                shown.set(shown.get() + 1);
            });
            assert_eq!((count, shown.get()), (n / 2, cap.min(n / 2)));
        }
    }
}
