use super::*;

#[test]
fn compact_vertices_preserve_attributes_and_rounded_leaf_edges() {
    // Include signed zero and values where subtracting before conversion changes the edge.
    let mut tree = Bvh::default();
    for i in 0..257 {
        let x = i as f64;
        tree.v.push(Vertex {
            p: [16777216. + x, -x / 3., x.sin()],
            n: [x.cos(), 0., -0.],
            base: [x / 256., 0.75, 1.],
            local: [-x, x * x, x / 7.],
        });
        tree.t.push(Tri {
            ids: [i, (i + 1) % 257, (i + 129) % 257],
            object: i % 256,
            shadow: i % 2 == 0,
            back: i % 3 == 0,
        });
    }
    // Use a non-self-inverse permutation to catch direction mistakes.
    let order: Vec<_> = (0..257).map(|i| (i + 17) % 257).collect();
    let mut cdf = [[0.1, 2.], [0.5, 73.], [0.9, 169.]];
    let original = cdf;
    remap_photons(&mut cdf, &order);
    for ([area, slot], [expected, id]) in cdf.into_iter().zip(original) {
        assert_eq!(area.to_bits(), expected.to_bits());
        assert_eq!(order[slot as usize], id as usize);
    }
    let (vertices, leaves) = pack_geometry(&tree, Some(&order));
    assert_eq!(size_of::<PackedVertex>(), 48);
    for (i, v) in tree.v.iter().enumerate() {
        for (j, attr) in [v.p, v.n, v.base].into_iter().enumerate() {
            assert_eq!(
                vertices[i][j].map(f32::to_bits),
                row(attr, v.local[j]).map(f32::to_bits)
            );
        }
        let t = &tree.t[order[i]];
        let words = leaf_words(t, order[i]);
        for (j, id) in t.ids.into_iter().enumerate() {
            for k in 0..3 {
                let p = tree.v[id].p[k] as f32;
                let expected = if j == 0 {
                    p
                } else {
                    p - tree.v[t.ids[0]].p[k] as f32
                };
                assert_eq!(leaves[i][j][k], expected.to_bits());
            }
            assert_eq!(leaves[i][j][3], words[j]);
        }
    }
}

#[test]
fn packed_leaf_round_trips_every_flag_and_permutation_boundary() {
    assert_eq!(std::mem::size_of::<PackedTriangle>(), 48);
    let mask = (1 << 22) - 1;
    for flags in 0..1024 {
        for id in [0, 1, 1023, 1024, 1025, 65535, 65536, 499999, 0xfffff] {
            let tri = Tri {
                ids: [mask, mask - flags, id],
                object: flags >> 2,
                shadow: flags & 2 != 0,
                back: flags & 1 != 0,
            };
            // Mirror the shader's three vertex loads and primitive remap.
            let words = leaf_words(&tri, id).map(|v| v as usize);
            assert_eq!(words.map(|v| v & mask), tri.ids);
            assert_eq!(words[0] >> 22, flags);
            assert_eq!((words[1] >> 22) | ((words[2] >> 22) << 10), id);
        }
    }
}

// Probe production traversal directly. No denoiser or pixel quantization can hide a miss.
const PROBE: &str = r#"
@compute @workgroup_size(64)
fn probe(@builtin(global_invocation_id) id:vec3u){
    let i=id.x;
    let o=vec3f((vec2f(f32(i%64u),f32(i/64u))-32.)/24.,0.);
    let d=vec3f(0.,0.,-1.);
    let a=traceTree(o,d,0.01,3.,false,false);
    let b=traceTree(o,d,0.01,3.,true,false);
    let c=traceTree(o,d,0.01,1.,false,false);
    let flags=u32(occluded(o,d,0.01))+2u*u32(occluded(o,d,1.5))+4u*u32(occluded(o,d,2.5));
    outputColor[i]=vec4f(f32(a.index+1u),f32(b.index+1u),f32(c.index+1u),f32(flags));
}
"#;

#[test]
#[ignore = "requires a ray-query adapter"]
fn shared_edges_ties_and_shadow_intervals() {
    let gpu = engine().as_ref().unwrap();
    assert!(gpu.hardware);
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut scene = super::super::tests::fixture();
    let mut rear = scene.objects[0].clone();
    rear.id = "rear".into();
    rear.casts_shadow = true;
    scene.objects.push(rear);
    let sample = super::super::tests::sample(&scene);
    let settings = Settings::default();
    let mut world = World::with_history(&sample, &settings, None, true).unwrap();
    // Two squares. Duplicate both triangles to exercise exact ties. Only the
    // rear square casts shadows, so the closest camera hit cannot end a shadow.
    let mut tree = Bvh::default();
    for z in [-1., -2.] {
        let i = tree.v.len();
        for [x, y] in [[-1., -1.], [1., -1.], [-1., 1.], [1., 1.]] {
            tree.v.push(Vertex {
                p: [x, y, z],
                n: [0., 0., 1.],
                base: [1.; 3],
                local: [x, y, z],
            });
        }
        for ids in [[i, i + 1, i + 2], [i + 3, i + 2, i + 1]] {
            for _ in 0..2 {
                tree.t.push(Tri {
                    ids,
                    object: usize::from(z == -2.),
                    back: true,
                    shadow: z == -2.,
                });
            }
        }
    }
    // Put the first duplicate pair in different leaves. Negative Z visits
    // the second leaf first on CPU. GPU closest-hit ties use the lower ID.
    for (start, len, left, right) in [
        (0, 8, 1, 4),
        (0, 4, 2, 3),
        (0, 1, 0, 0),
        (1, 3, 0, 0),
        (4, 4, 0, 0),
    ] {
        tree.nodes.push(Node {
            axis: 2,
            start,
            len,
            left,
            right,
            lo: [-1., -1., -2.],
            hi: [1., 1., -1.],
        });
    }
    let ray = Ray {
        o: [-0.5, -0.5, 0.],
        d: [0., 0., -1.],
    };
    let cpu = tree.trace(ray, 0.01, 3., false).unwrap();
    assert_eq!((cpu.index, cpu.t), (1, 1.));
    world.tree = Arc::new(tree);
    let (positions, triangles) = pack_geometry(&world.tree, None);
    let upload = |contents: &[u8], usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents,
            usage,
        })
    };
    use wgpu::BufferUsages as U;
    let vertices = upload(bytemuck::cast_slice(&positions), U::BLAS_INPUT);
    let tris = upload(bytemuck::cast_slice(&triangles), U::STORAGE);
    let mut encoder = device.create_command_encoder(&Default::default());
    let accel = acceleration::build(
        device,
        queue,
        &mut encoder,
        &world,
        &mut 0,
        acceleration::Layout::Camera(&vertices, &positions),
        None,
    )
    .unwrap();
    // Force descending BVH IDs within each instance so a slot-based tie
    // breaker would select the wrong member of every duplicate pair.
    let order = [3, 2, 1, 0, 7, 6, 5, 4];
    let (_, local) = pack_geometry(&world.tree, Some(&order));
    let local_tris = upload(bytemuck::cast_slice(&local), U::STORAGE);
    let local_accel = acceleration::build(
        device,
        queue,
        &mut encoder,
        &world,
        &mut 0,
        acceleration::Layout::Instances(&order),
        None,
    )
    .unwrap();
    queue.submit([encoder.finish()]);
    let mut cfg = [[0f32; 4]; 5];
    cfg[4][0] = world.tree.nodes.len() as f32;
    let params = upload(bytemuck::cast_slice(&cfg), U::STORAGE);
    for (hardware, wide, dedicated, local) in [
        (true, false, false, false),
        (true, false, true, false),
        (true, false, false, true),
        (true, false, true, true),
        (false, false, false, false),
        (false, true, false, false),
    ] {
        let (tris, accel) = if local {
            (&local_tris, &local_accel)
        } else {
            (&tris, &accel)
        };
        let mut src = kernel::variant(wide, hardware, false, false, dedicated);
        if local {
            src = kernel::instanced(src);
            src.push_str("fn ordinal(id:u32)->u32{if id==0xffffffffu{return 0u;}return primitiveId(id)+1u;}\n");
            src.push_str(
                &PROBE
                    .replace("a.index+1u", "ordinal(a.index)")
                    .replace("b.index+1u", "ordinal(b.index)")
                    .replace("c.index+1u", "ordinal(c.index)"),
            );
        } else {
            src.push_str(PROBE);
        }
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("probe"),
            compilation_options: Default::default(),
            cache: None,
        });
        let output = upload(&[0; 65536], U::STORAGE | U::COPY_SRC);
        let mut rows = Vec::new();
        if wide {
            wide::pack(&world.tree.nodes, 0, &mut rows);
        } else {
            nodes(&world.tree, 0, world.tree.nodes.len(), &mut rows);
        }
        let bounds = upload(bytemuck::cast_slice(&rows), U::STORAGE);
        let mut entries = vec![
            (3, tris.as_entire_binding()),
            (13, output.as_entire_binding()),
        ];
        if hardware {
            entries.push((17, accel.tlas.as_binding()));
        } else {
            entries.push((1, bounds.as_entire_binding()));
            if !wide {
                entries.push((0, params.as_entire_binding()));
            }
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries
                .into_iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
                .collect::<Vec<_>>(),
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(64, 1, 1);
        }
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        wgpu::util::DownloadBuffer::read_buffer(device, queue, &output.slice(..), move |r| {
            tx.send(r).unwrap()
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .unwrap();
        let bytes = rx.recv().unwrap().unwrap();
        for (i, &pixel) in bytemuck::cast_slice::<_, [f32; 4]>(&bytes)
            .iter()
            .enumerate()
        {
            let (x, y) = ((i % 64) as i32 - 32, (i / 64) as i32 - 32);
            let extent = x.abs().max(y.abs());
            // An outer silhouette has no adjacent primitive to own its boundary.
            if extent == 24 {
                continue;
            }
            if extent > 24 {
                assert_eq!(pixel, [0.; 4]);
                continue;
            }
            let [front, rear, exclusive, flags] = pixel;
            for id in [front, rear - 4.] {
                // Either half may own the shared edge, but the duplicate must lose.
                assert!(
                    match (x + y).cmp(&0) {
                        std::cmp::Ordering::Less => id == 1.,
                        std::cmp::Ordering::Equal => id == 1. || id == 3.,
                        std::cmp::Ordering::Greater => id == 3.,
                    },
                    "hardware={hardware} wide={wide} dedicated={dedicated} ({x},{y}) {pixel:?}"
                );
            }
            assert_eq!(
                [exclusive, flags],
                [0., 3.],
                "dedicated={dedicated} ({x},{y})"
            );
        }
    }
}
