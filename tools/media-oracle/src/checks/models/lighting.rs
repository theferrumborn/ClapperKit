use super::*;
const SIZE: (usize, usize) = (320, 180);
fn make(p: &Path, mode: &str) -> Result<()> {
    let (mut d, mut bin) = split(Path::new("examples/gltf-import/punctual-box.glb"))?;
    d["nodes"][1]["rotation"] = json!([0, 0, 0, 1]);
    d["nodes"][1]["translation"] = json!([0, 0, 0]);
    let mut accessor = |values: &[f32], kind: &str| {
        while bin.len() % 4 != 0 {
            bin.push(0)
        }
        let views = d["bufferViews"].as_array_mut().unwrap();
        let idx = views.len();
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":values.len()*4}));
        for value in values {
            bin.extend(value.to_le_bytes())
        }
        let mut v = json!({"bufferView":idx,"componentType":5126,"count":2,"type":kind});
        if kind == "SCALAR" {
            v["min"] = json!([0]);
            v["max"] = json!([1])
        }
        let a = d["accessors"].as_array_mut().unwrap();
        a.push(v);
        a.len() - 1
    };
    let times = accessor(&[0., 1.], "SCALAR");
    let t = accessor(&[0., 0., 0., 3., 1., 0.], "VEC3");
    let q = std::f32::consts::FRAC_1_SQRT_2;
    let r = accessor(&[0., 0., 0., 1., 0., 0., q, q], "VEC4");
    d["animations"] = json!([{"name":"moving rig","samplers":[{"input":times,"output":t,"interpolation":mode},{"input":times,"output":r,"interpolation":mode}],"channels":[{"sampler":0,"target":{"node":1,"path":"translation"}},{"sampler":1,"target":{"node":1,"path":"rotation"}}]}]);
    d["buffers"][0]["byteLength"] = json!(bin.len());
    glb(p, &d, bin)
}
fn import(
    c: &Check,
    src: &Path,
    name: &str,
    rest: bool,
    linked: bool,
    step: bool,
    negative: bool,
) -> Result<PathBuf> {
    let dir = c.work.join(name);
    fs::create_dir(&dir)?;
    let dst = dir.join("scene.json");
    let mut args = vec![
        "model",
        "import",
        path(src),
        "--output",
        path(&dst),
        "--width",
        "320",
        "--height",
        "180",
        "--frames",
        if step { "6" } else { "32" },
        "--fps",
        if step { "4" } else { "30000/1001" },
        "--scene-lights",
        "--pbr",
    ];
    if rest {
        args.push("--rest-pose")
    } else {
        args.extend(["--animation", "0"])
    }
    if linked {
        args.push("--linked")
    }
    if negative {
        assert!(c.reject(&args)?.contains("animated punctual light") && !dst.exists())
    } else {
        let r = c.call(&args)?;
        assert_eq!(r["source_light_count"], 3);
        if !rest {
            assert_eq!(r["animation"]["index"], 0)
        }
    }
    Ok(dst)
}
fn lamps(d: &mut V) -> &mut Vec<V> {
    d["layers"][0]["content"]["scene"]["lights"]
        .as_array_mut()
        .unwrap()
}
fn pose(mut d: V, t: f64) -> V {
    let a = t * std::f64::consts::FRAC_PI_2;
    let (s, c) = a.sin_cos();
    for (l, (x, y)) in lamps(&mut d).iter_mut().zip([(1., -1.25), (-0.125, 0.25)]) {
        l["emitter"]["position"] = json!([3. * t + c * x - s * y, t + s * x + c * y, 2]);
        l["rotation_xyzw"] = json!([0, 0, (a / 2.).sin(), (a / 2.).cos()]);
        l["rotation_keys"] = json!([]);
        l.as_object_mut().unwrap().remove("position_tracks");
    }
    d
}
pub(in crate::checks) fn lights(c: &mut Check, baseline: bool, step: bool) -> Result<()> {
    let src = c.work.join("rig.glb");
    make(&src, "LINEAR")?;
    let expanded = import(c, &src, "expanded", false, false, false, baseline)?;
    let linked = import(c, &src, "linked", false, true, false, baseline)?;
    if baseline {
        return Ok(());
    }
    let rest = import(c, &src, "rest", true, false, false, false)?;
    let base = read(&rest)?;
    let restored = restore(c, &linked, "4194304")?;
    let mut pairs = vec![];
    for f in [0, 10, 20, 30] {
        let t = f as f64 * 1001. / 30000.;
        let a = t * std::f64::consts::FRAC_PI_4;
        let (mut d, bin) = split(&src)?;
        d["nodes"][1]["translation"] = json!([3. * t, t, 0]);
        d["nodes"][1]["rotation"] = json!([0, 0, a.sin(), a.cos()]);
        let static_src = c.work.join(format!("fixed-{f}.glb"));
        glb(&static_src, &d, bin)?;
        let fixed = import(
            c,
            &static_src,
            &format!("fixed-{f}"),
            true,
            false,
            false,
            false,
        )?;
        let manual = rest.with_file_name(format!("manual-{f}.json"));
        write(&manual, &pose(base.clone(), t))?;
        pairs.push((f, manual, fixed))
    }
    for b in ["cpu", "gpu"] {
        let mut views = vec![];
        for (f, manual, fixed) in &pairs {
            let expected = c.image(manual, b, *f, SIZE)?;
            assert!(expected == c.image(fixed, b, *f, SIZE)?, "manual vs glTF");
            let view = c.image(&expanded, b, *f, SIZE)?;
            assert!(
                view == c.image(&linked, b, *f, SIZE)?
                    && view == c.image(&restored, b, *f, SIZE)?
            );
            parity(&expected, &view, 1, 50);
            views.push(view)
        }
        assert!(diff(&views[0], &views[3], 0) > 500);
        for i in 0..2 {
            let mut ctrl = base.clone();
            lamps(&mut ctrl)[i]["intensity"] = json!(0);
            let file = rest.with_file_name(format!("omit-{i}.json"));
            write(&file, &ctrl)?;
            assert!(diff(&views[0], &c.image(&file, b, 0, SIZE)?, 0) > 500)
        }
        assert!(
            c.video(&expanded, b, SIZE, 4, (30000, 1001), 80)?.yuv
                == c.video(&linked, b, SIZE, 4, (30000, 1001), 80)?.yuv
        )
    }
    edits(c, &rest, &linked)?;
    if step {
        shutter(c)?
    }
    Ok(())
}
fn edits(c: &mut Check, rest: &Path, linked: &Path) -> Result<()> {
    let mut d = read(rest)?;
    let layer = d["layers"][0]["id"].clone();
    let id = lamps(&mut d)[0]["id"].clone();
    let x = lamps(&mut d)[0]["emitter"]["position"][0].as_f64().unwrap();
    let sun = lamps(&mut d)
        .iter()
        .find(|l| l["emitter"].is_null())
        .unwrap()["id"]
        .clone();
    let set = json!({"type":"set_native_light_position_track","id":layer,"light_id":id,"track":{"axis":"x","keyframes":[{"frame":0,"value":x},{"frame":20,"value":x+3.}]}});
    let remove =
        json!({"type":"remove_native_light_position_track","id":layer,"light_id":id,"axis":"x"});
    fn edit(c: &Check, source: &Path, name: &str, ops: V, bad: bool) -> Result<PathBuf> {
        let request = c.work.join("operations.json");
        write(&request, &json!({"version":1,"operations":ops}))?;
        let dst = source.with_file_name(format!("{name}.json"));
        let args = [
            "edit",
            path(source),
            "--ops",
            path(&request),
            "--output",
            path(&dst),
        ];
        if bad {
            c.reject(&args)?;
            assert!(!dst.exists())
        } else {
            c.call(&args)?;
        }
        Ok(dst)
    }
    let edited = edit(c, rest, "edited", json!([set]), false)?;
    for b in ["cpu", "gpu"] {
        let mut seen = std::collections::HashSet::new();
        for f in [0, 10, 20] {
            lamps(&mut d)[0]["emitter"]["position"][0] = json!(x + 3. * f as f64 / 20.);
            let manual = rest.with_file_name(format!("axis-{f}.json"));
            write(&manual, &d)?;
            let p = c.image(&manual, b, f, SIZE)?;
            assert!(p == c.image(&edited, b, f, SIZE)?);
            seen.insert(p);
        }
        assert_eq!(seen.len(), 3)
    }
    let original = c.call(&["validate", path(rest)])?["content_hash"].clone();
    let reverted = edit(c, &edited, "reverted", json!([remove]), false)?;
    assert_eq!(
        original,
        c.call(&["validate", path(&reverted)])?["content_hash"]
    );
    let mut invalid = set.clone();
    invalid["light_id"] = sun.clone();
    let mut rm = remove;
    rm["light_id"] = sun;
    edit(c, rest, "directional", json!([invalid, rm]), true)?;
    edit(c, linked, "unsupported", json!([set]), true)?;
    invalid["light_id"] = json!("missing");
    edit(c, rest, "invalid", json!([set, invalid]), true)?;
    assert_eq!(original, c.call(&["validate", path(rest)])?["content_hash"]);
    Ok(())
}
fn shutter(c: &mut Check) -> Result<()> {
    let src = c.work.join("step.glb");
    make(&src, "STEP")?;
    let output = json!({"temporal":{"type":"motion_blur","samples":4,"shutter":{"numerator":1,"denominator":1}}});
    let a = import(c, &src, "step", false, false, true, false)?;
    let b = import(c, &src, "step-linked", false, true, true, false)?;
    for p in [&a, &b] {
        let mut d = read(p)?;
        d["output"] = output.clone();
        write(p, &d)?
    }
    let rest = import(c, &src, "step-rest", true, false, true, false)?;
    let mut d = read(&rest)?;
    let mut end = pose(d.clone(), 1.);
    for (l, r) in lamps(&mut d).iter_mut().zip(lamps(&mut end)).take(2) {
        let keys = |x: &V, y: &V, k: &str| json!([{"frame":0,(k):x,"easing":{"type":"step"}},{"frame":4,(k):y,"easing":{"type":"step"}}]);
        let mut tracks = vec![];
        for (i, axis) in ["x", "y", "z"].iter().enumerate() {
            let x = &l["emitter"]["position"][i];
            let y = &r["emitter"]["position"][i];
            if x != y {
                tracks.push(json!({"axis":axis,"keyframes":keys(x,y,"value")}))
            }
        }
        l["position_tracks"] = json!(tracks);
        if l["emitter"]["type"] == "spot" {
            l["rotation_keys"] = keys(&l["rotation_xyzw"], &r["rotation_xyzw"], "value_xyzw")
        }
    }
    d["output"] = output;
    let reference = rest.with_file_name("shutter.json");
    write(&reference, &d)?;
    for backend in ["cpu", "gpu"] {
        let mut seen = std::collections::HashSet::new();
        for f in [3, 4, 5] {
            let p = c.image(&a, backend, f, SIZE)?;
            assert!(p == c.image(&b, backend, f, SIZE)?);
            parity(&p, &c.image(&reference, backend, f, SIZE)?, 1, 0);
            seen.insert(p);
        }
        assert_eq!(seen.len(), 3)
    }
    Ok(())
}
