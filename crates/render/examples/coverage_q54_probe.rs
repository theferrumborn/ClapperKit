//! Research-only Q54 limb emulation of legacy binary64 edge signs on Metal.
// This is not a rasterizer, nor a proof for every projected point or device.

#[cfg(all(feature = "gpu", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{sync::mpsc, time::Duration};
    use wgpu::util::DeviceExt;
    const SHADER: &str = r#"
struct Wide { w: array<u32, 5> }
struct Signed { mag: Wide, neg: bool }
@group(0) @binding(0) var<storage,read> input: array<u32>;
@group(0) @binding(1) var<storage,read_write> output: array<u32>;
fn zero() -> Wide { return Wide(array<u32,5>(0u,0u,0u,0u,0u)); }
fn cmp(a: Wide, b: Wide) -> i32 {
  for(var i:i32=4; i>=0; i--) {
    let x=a.w[u32(i)]; let y=b.w[u32(i)];
    if x!=y { return select(-1,1,x>y); }
  }
  return 0;
}
fn sub(a: Wide,b: Wide) -> Wide {
  var r=zero(); var borrow=0u;
  for(var i:u32=0u;i<5u;i++) {
    let t=a.w[i]-b.w[i]; let c=select(0u,1u,a.w[i]<b.w[i]);
    r.w[i]=t-borrow; borrow=c|select(0u,1u,t<borrow);
  }
  return r;
}
fn bit(v:Wide,index:u32)->u32 { return (v.w[index/32u] >> (index%32u)) & 1u; }
fn round53(v:Wide)->Wide {
  var high:i32=-1;
  for(var i:i32=159;i>=0;i--) { if bit(v,u32(i))!=0u { high=i; break; } }
  if high<=52 { return v; }
  let cut=u32(high-52); var r=v; var sticky=0u;
  for(var i:u32=0u;i<cut;i++) { if i+1u<cut { sticky=sticky|bit(v,i); } }
  let up=bit(v,cut-1u)!=0u && (sticky!=0u || bit(v,cut)!=0u);
  for(var i:u32=0u;i<cut;i++) { r.w[i/32u]=r.w[i/32u] & ~(1u << (i%32u)); }
  if up {
    var i=cut; var carry=1u;
    loop {
      if carry==0u || i>=160u { break; }
      let mask=1u << (i%32u);
      if (r.w[i/32u]&mask)==0u { r.w[i/32u]=r.w[i/32u]|mask; carry=0u; }
      else { r.w[i/32u]=r.w[i/32u]&~mask; i++; }
    }
  }
  return r;
}
fn signed_sub(a:Wide,b:Wide)->Signed {
  let c=cmp(a,b);
  if c>=0 { return Signed(round53(sub(a,b)),false); }
  return Signed(round53(sub(b,a)),true);
}
fn digit(v:Wide,i:u32)->u32 { return (v.w[i/2u] >> ((i%2u)*16u)) & 65535u; }
fn set_digit(v:ptr<function,Wide>,i:u32,x:u32) {
  let shift=(i%2u)*16u; let mask=65535u << shift;
  (*v).w[i/2u]=((*v).w[i/2u]&~mask)|((x&65535u)<<shift);
}
fn product(a:Signed,b:Signed)->Signed {
  var r=zero();
  // Q54 coordinate differences need at most 67 bits: five 16-bit digits suffice.
  for(var i:u32=0u;i<5u;i++) {
    var carry=0u;
    for(var j:u32=0u;j<5u;j++) {
      let k=i+j; let x=digit(r,k)+digit(a.mag,i)*digit(b.mag,j)+carry;
      set_digit(&r,k,x&65535u); carry=x>>16u;
    }
    var k=i+5u;
    loop {
      if carry==0u || k>=10u { break; }
      let x=digit(r,k)+carry; set_digit(&r,k,x&65535u); carry=x>>16u; k++;
    }
  }
  r=round53(r);
  return Signed(r,(a.neg!=b.neg) && cmp(r,zero())!=0);
}
fn ordering(a:Signed,b:Signed)->i32 {
  if a.neg!=b.neg { return select(1,-1,a.neg); }
  let c=cmp(a.mag,b.mag); return select(c,-c,a.neg);
}
fn coord(base:u32)->Wide {
  var r=zero(); r.w[0]=input[base]; r.w[1]=input[base+1u]; r.w[2]=input[base+2u]; return r;
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id:vec3<u32>) {
  let i=id.x; if i>=arrayLength(&output) { return; }
  let k=i*18u;
  let ax=coord(k); let ay=coord(k+3u); let bx=coord(k+6u); let by=coord(k+9u); let px=coord(k+12u); let py=coord(k+15u);
  let dx=signed_sub(bx,ax); let dy=signed_sub(by,ay);
  let left=product(dx,signed_sub(py,ay)); let right=product(dy,signed_sub(px,ax));
  let sign=ordering(left,right);
  let tl=dy.neg || (cmp(dy.mag,zero())==0 && !dx.neg && cmp(dx.mag,zero())!=0);
  let inside=sign>0 || (sign==0 && tl);
  output[i]=u32(sign+1)|select(0u,4u,inside);
}
"#;
    let mut cases: Vec<[f64; 6]> = Vec::new();
    // Construct the earlier cancellation/tie control using only [0,4096] screen values.
    let n = (1_u64 << 34) as f64 / (1_u64 << 24) as f64;
    let q = 1.0 / (1_u64 << 24) as f64;
    let (x, y) = (2048.5, 1080.5);
    cases.push([x - n, y - n - q, x + n + q, y + n + 2.0 * q, x, y]);
    cases.push([x + n + q, y + n + 2.0 * q, x - n, y - n - q, x, y]);
    cases.extend([
        [0.0, 0.0, 4096.0, 2048.0, 2048.5, 1024.5],
        [4096.0, 2048.0, 0.0, 0.0, 2048.5, 1024.5],
        [0.0, 2.5, 4096.0, 2.5, 1024.5, 2.5],
    ]);
    let mut state = 0x168d_42b9_aa52_0931_u64;
    for _ in 0..10_000 {
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut c = [0.0; 6];
        for v in &mut c {
            // Actual f32 clip coordinates at w=1 with the production projection order.
            let clip = ((next() as u32 as i32) as f32) / (i32::MAX as f32);
            *v = 4096.0 * (f64::from(clip.clamp(-1.0, 1.0)) + 1.0) * 0.5;
        }
        cases.push(c);
    }
    // Sample actual clipped f32 endpoints across the complete prepared W exponent range.
    // Every case uses an admitted viewport and a pixel center, with a near-collinear edge
    // and its reverse; conversion follows the CPU viewport's binary64 operation order.
    for _ in 0..20_000 {
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let width = (next() % 4096 + 1) as u32;
        let max_height = (8_388_608 / width).min(4096);
        let height = (next() % u64::from(max_height) + 1) as u32;
        let point = [
            (next() % u64::from(width)) as f64 + 0.5,
            (next() % u64::from(height)) as f64 + 0.5,
        ];
        let direction = [
            ((next() % 4001) as f64 - 2000.0) / 2048.0,
            ((next() % 4001) as f64 - 2000.0) / 2048.0,
        ];
        let scale = (next() % 2048 + 1) as f64;
        let offset = ((next() % 9) as i64 - 4) as f64 * 2_f64.powi(-24);
        let mut projected = [[0.0; 2]; 2];
        for (i, out) in projected.iter_mut().enumerate() {
            let exponent = 95 + (next() % 33) as u32;
            let mantissa = if exponent == 127 {
                0
            } else {
                next() as u32 & 0x7fffff
            };
            let w = f32::from_bits((exponent << 23) | mantissa);
            let sign = if i == 0 { -1.0 } else { 1.0 };
            let sx = (point[0] + sign * direction[0] * scale).clamp(0.0, f64::from(width));
            let sy =
                (point[1] + sign * direction[1] * scale + offset).clamp(0.0, f64::from(height));
            let x = (((2.0 * sx / f64::from(width) - 1.0) * f64::from(w)) as f32).clamp(-w, w);
            let y = (((1.0 - 2.0 * sy / f64::from(height)) * f64::from(w)) as f32).clamp(-w, w);
            *out = [
                f64::from(width) * (f64::from(x) / f64::from(w) + 1.0) * 0.5,
                f64::from(height) * (1.0 - f64::from(y) / f64::from(w)) * 0.5,
            ];
        }
        cases.push([
            projected[0][0],
            projected[0][1],
            projected[1][0],
            projected[1][1],
            point[0],
            point[1],
        ]);
        cases.push([
            projected[1][0],
            projected[1][1],
            projected[0][0],
            projected[0][1],
            point[0],
            point[1],
        ]);
    }
    // Near-collinear dyadic pairs stress separately rounded products and edge ties;
    // these controls need not be reachable from canonical f32 clip coordinates.
    for i in 0..4096_u64 {
        let magnitude = ((1_u64 << 33) + i * 2_097_151) as f64;
        let d = 1.0 / (1_u64 << 25) as f64;
        let a = [2048.5 - magnitude * d, 1024.5 - (magnitude + 1.0) * d];
        let b = [
            2048.5 + (magnitude + 1.0) * d,
            1024.5 + (magnitude + 2.0) * d,
        ];
        cases.push([a[0], a[1], b[0], b[1], 2048.5, 1024.5]);
        cases.push([b[0], b[1], a[0], a[1], 2048.5, 1024.5]);
    }
    // Exercise perspective divisions with independently rounded f32 clip/W pairs;
    // points are actual pixel centers in an admitted 4096-by-2048 viewport.
    for _ in 0..10_000 {
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut vertex = || {
            let w = ((next() % 10_000 + 1) as f32) / 100.0;
            let x = (((next() as u32 as i32) as f32) / (i32::MAX as f32)).clamp(-1.0, 1.0) * w;
            let y = (((next() as u32 as i32) as f32) / (i32::MAX as f32)).clamp(-1.0, 1.0) * w;
            [
                4096.0 * (f64::from(x) / f64::from(w) + 1.0) * 0.5,
                2048.0 * (1.0 - f64::from(y) / f64::from(w)) * 0.5,
            ]
        };
        let a = vertex();
        let b = vertex();
        let p = [(next() % 4096) as f64 + 0.5, (next() % 2048) as f64 + 0.5];
        cases.push([a[0], a[1], b[0], b[1], p[0], p[1]]);
    }
    // Add high-resolution Q54 controls. Integers are first rounded through binary64,
    // so every resulting screen value can be compared directly to the f64 oracle.
    for _ in 0..10_000 {
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut c = [0.0; 6];
        for v in &mut c {
            *v = ((next() & ((1_u64 << 62) - 1)) as f64) / (1_u64 << 50) as f64;
        }
        cases.push(c);
    }
    let oracle = |c: [f64; 6]| {
        let [ax, ay, bx, by, px, py] = c;
        let dx = bx - ax;
        let dy = by - ay;
        let edge = dx * (py - ay) - dy * (px - ax);
        let sign = if edge > 0.0 {
            1_i32
        } else if edge < 0.0 {
            -1
        } else {
            0
        };
        let inside = sign > 0 || (sign == 0 && (dy < 0.0 || (dy == 0.0 && dx > 0.0)));
        ((sign + 1) as u32) | if inside { 4 } else { 0 }
    };
    let expected: Vec<u32> = cases.iter().copied().map(oracle).collect();
    // Rounded f64 cancellation yields a tie; reversing the edge flips top-left ownership.
    assert_eq!((expected[0], expected[1]), (1, 5));
    let mut input = Vec::<u32>::with_capacity(cases.len() * 18);
    for case in &cases {
        for &v in case {
            assert!(v.is_finite() && (0.0..=4096.0).contains(&v));
            let scaled = v * 2_f64.powi(54);
            let n = scaled as u128;
            assert_eq!(n as f64, scaled);
            input.extend([n as u32, (n >> 32) as u32, (n >> 64) as u32]);
        }
    }
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("q54-probe"),
        ..Default::default()
    }))?;
    let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cases"),
        contents: bytemuck::cast_slice(&input),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (expected.len() * 4) as u64;
    let result = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("result"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let run = |shader_source: String| -> Result<Vec<u32>, Box<dyn std::error::Error>> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("q54-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source.into()),
        });
        let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("q54-pipe"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("q54-bind"),
            layout: &pipe.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: source.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: result.as_entire_binding(),
                },
            ],
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipe);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups((cases.len() as u32).div_ceil(64), 1, 1);
        }
        enc.copy_buffer_to_buffer(&result, 0, &readback, 0, size);
        let submission = queue.submit([enc.finish()]);
        let (s, r) = mpsc::sync_channel(1);
        readback.slice(..).map_async(wgpu::MapMode::Read, move |x| {
            let _ = s.send(x);
        });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(120)),
        })?;
        r.recv_timeout(Duration::from_secs(1))??;
        let mapped = readback.slice(..).get_mapped_range()?;
        let v = bytemuck::cast_slice::<u8, u32>(&mapped).to_vec();
        drop(mapped);
        readback.unmap();
        Ok(v)
    };
    let actual = run(SHADER.into())?;
    let mut bad = 0;
    for (i, (&a, &b)) in actual.iter().zip(&expected).enumerate() {
        if a != b {
            if bad < 5 {
                eprintln!("mismatch {i}: {:?} {a} != {b}", cases[i]);
            }
            bad += 1;
        }
    }
    println!(
        "adapter={:?} cases={} mismatches={bad}",
        adapter.get_info(),
        cases.len()
    );
    if bad != 0 {
        return Err("Q54 Metal mismatch".into());
    }
    let neg = run(SHADER.replace(
        "let sign=ordering(left,right);",
        "let sign=ordering(right,left);",
    ))?;
    let rejected = neg.iter().zip(&expected).filter(|(a, b)| a != b).count();
    println!("reversed_product_negative_mismatches={rejected}");
    if rejected == 0 {
        return Err("negative control unexpectedly passed".into());
    }
    Ok(())
}
#[cfg(not(all(feature = "gpu", target_os = "macos")))]
fn main() {
    eprintln!("requires macOS and gpu feature");
}
