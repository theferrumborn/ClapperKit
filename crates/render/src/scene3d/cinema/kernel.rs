// Omit unused traversal storage and RNG math before driver compilation.
// Markers delimit alternatives in a single source with shared hit handling.
pub fn source(wide: bool, hardware: bool, stratified: bool, counters: bool) -> String {
    variant(wide, hardware, stratified, counters, false)
}
pub fn variant(
    wide: bool,
    hardware: bool,
    stratified: bool,
    counters: bool,
    visibility_only: bool,
) -> String {
    let mut shader = String::new();
    if hardware {
        shader.push_str("enable wgpu_ray_query;\n");
    }
    if counters {
        // Only diagnostic variants carry atomic operations or a counter binding.
        shader.push_str(include_str!("counters.wgsl"));
    }
    let transport = include_str!("transport.wgsl");
    if hardware && visibility_only {
        // Inline exactly the same edge tests without extending live hit state.
        let (_, leaf) = transport.split_once("// @leaf-begin").unwrap();
        let (leaf, _) = leaf.split_once("// @leaf-end").unwrap();
        let visibility = include_str!("visibility.wgsl").replace("// @leaf", leaf);
        if counters {
            shader.push_str(&visibility.replace("// @count ", ""));
        } else {
            shader.push_str(&visibility);
        }
    } else {
        shader.push_str("fn occluded(o:vec3f,d:vec3f,near:f32)->bool{return traceTree(o,d,near,1e30,true,true).index!=0xffffffffu;}\n");
    }
    let mut emit = true;
    for line in transport.lines() {
        match line.trim() {
            "// @leaf-begin" | "// @leaf-end" => continue,
            "// @software" => emit = !hardware,
            "// @query-or-tree" => {
                // Share the entire leaf test including culling and exact hit arithmetic.
                if hardware {
                    if counters {
                        shader.push_str(&include_str!("query.wgsl").replace("// @count ", ""));
                    } else {
                        shader.push_str(include_str!("query.wgsl"));
                    }
                }
                emit = true;
            }
            "// @wide" => emit = wide && !hardware,
            "// @binary" => emit = !wide && !hardware,
            "// @jitter" => emit = !stratified,
            "// @stratified" => emit = stratified,
            "// @end" => emit = true,
            code if code.starts_with("// @count ") => {
                if emit && counters {
                    shader.push_str(&code["// @count ".len()..]);
                    shader.push('\n');
                }
            }
            _ if emit => {
                shader.push_str(line);
                shader.push('\n');
            }
            _ => {}
        }
    }
    shader
}

// Fold only facts that hold for the complete set of objects in this frame.
// No floating point expression or random sample is reordered.
pub fn specialized(
    mut source: String,
    group: [u32; 2],
    lights: usize,
    all_cast: bool,
    glass: bool,
    bump: bool,
    coat: bool,
) -> String {
    source = source.replace(
        "@workgroup_size(8,8)",
        &format!("@workgroup_size({},{})", group[0], group[1]),
    );
    if (1..=8).contains(&lights) {
        source = source
            .replace("j<u32(cfg[3].w)", "j<LIGHT_COUNT")
            .replace("LIGHT_COUNT", &format!("{lights}u"));
    }
    if all_cast {
        source = source.replace("if shadow && (flags&2u)==0u{continue;}", "");
    }
    if !glass {
        source = source.replace("if glass>0. && rand()<glass{", "if false{");
    }
    if !bump {
        source = source.replace("if surf.y>0.{", "if false{");
    }
    if !coat {
        source = source.replace("if coat>0. && rand()<coatv{", "if false{");
    }
    source
}

// Use a direct leaf address. Defer the original primitive lookup until an
// exact tie, after the invalid-hit guard has short-circuited.
pub fn instanced(source: String) -> String {
    ["query","visibility"].into_iter().fold(source,|s,name|{
        s.replace(&format!("let j=rayQueryGetCandidateIntersection(&{name}).primitive_index;"),
          &format!("let candidate=rayQueryGetCandidateIntersection(&{name});\n        let j=candidate.instance_custom_data+candidate.primitive_index;"))
    }).replace("j<h.index", "primitiveId(j)<primitiveId(h.index)")
}

// Only source variants that opt into an estimator contain its private state.
pub fn sampling(mut src: String, flags: u8) -> String {
    fn replace_region(src: &mut String, begin: &str, end: &str, body: &str) {
        let a = src.find(begin).expect("missing Cinema shader region");
        let b = a + src[a..].find(end).expect("unclosed Cinema shader region") + end.len();
        src.replace_range(a..b, body);
    }
    if flags & 16 != 0 {
        src.push_str(include_str!("resampling.wgsl"));
        replace_region(
            &mut src,
            "// @direct-start",
            "// @direct-end",
            r#"
        // Resample first-hit lighting only. Keep the indirect clamp unchanged.
        let reuse=depth==0u && cfg[3].w>=2.;
        for(var light=0u;light<select(u32(cfg[3].w),1u,reuse);light++){
            var proposal=vec2f(f32(light),1.);
            if reuse{proposal=resampleLight(n);}
            let j=u32(proposal.x);
            let dir=cfg[8u+2u*j].xyz;
            let power=cfg[9u+2u*j].xyz*proposal.y;
"#,
        );
    }
    if flags & 32 != 0 && flags & 2 == 0 {
        src.push_str(include_str!("guiding.wgsl"));
        src = src
            .replace("// @reset-guide", "sector=4u;")
            .replace("// @train-guide", "trainGuide(p);")
            .replace(
                "// @apply-guide",
                r#"if depth==0u{
                directAtScatter=luminance((*ray).out.diff);
                (*ray).d=guidedDirection(n,r,height);
                (*ray).weight*=correction;
            }"#,
            );
    }
    if flags & 64 != 0 {
        replace_region(
            &mut src,
            "// @history-start",
            "// @history-end",
            include_str!("history.wgsl"),
        );
    }
    src
}

// Native widening multiply is optional. Retain the portable two-word path for
// every adapter without SHADER_INT64 and preserve all SplitMix64 state bits.
pub fn native_product(mut src: String) -> String {
    let start = src.find("fn product(").unwrap();
    let end = src.find("fn mixbits(").unwrap();
    src.replace_range(
        start..end,
        r#"fn product(a:vec2u,b:vec2u)->vec2u{
    let x=u64(a.x)|(u64(a.y)<<32u);
    let y=u64(b.x)|(u64(b.y)<<32u);
    let z=x*y;
    return vec2u(u32(z),u32(z>>32u));
}
"#,
    );
    src
}
