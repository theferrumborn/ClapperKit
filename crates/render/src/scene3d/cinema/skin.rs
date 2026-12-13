//! RGB random walk through a closed, two-layer participating solid.
use super::*;
fn phase(d: V, g: f64, rng: &mut Rng) -> V {
    let u = rng.next();
    let c = if g.abs() < 1e-6 {
        2. * u - 1.
    } else {
        (1. + g * g - ((1. - g * g) / (1. - g + 2. * g * u)).powi(2)) / (2. * g)
    }
    .clamp(-1., 1.);
    unit(add(
        scale(d, c),
        scale(unit(rng.disk(d)), (1. - c * c).sqrt()),
    ))
}
impl World<'_> {
    // Share a path across channels. Weighted delta tracking handles the
    // change of absorption and scattering at the epidermis without discrete marching.
    pub(super) fn skin_walk(
        &self,
        object: usize,
        entry: V,
        g: V,
        eye: V,
        eps: f64,
        rng: &mut Rng,
    ) -> V {
        let m = self.scene.source().materials[self.scene.objects()[object].material_index]
            .pbr
            .unwrap();
        let skin = m.skin.unwrap();
        let ior = f64::from(m.ior);
        let Some((d, f)) = interface(eye, g, 1. / ior) else {
            return ZERO;
        };
        let mut ray = Ray {
            o: sub(entry, scale(g, eps)),
            d,
        };
        let outer = (
            skin.epidermis_scattering.map(f64::from),
            skin.epidermis_absorption.map(f64::from),
        );
        let inner = (
            skin.dermis_scattering.map(f64::from),
            skin.dermis_absorption.map(f64::from),
        );
        let major = add(outer.0, outer.1)
            .into_iter()
            .chain(add(inner.0, inner.1))
            .fold(0., f64::max);
        let mut throughput = [1. - f; 3];
        let mut distance = 0.;
        // Limit pathological trapped paths. Null collisions do not change direction.
        for step in 0..128 {
            let travel = if major > 0. {
                -(-rng.next()).ln_1p() / major
            } else {
                f64::INFINITY
            };
            let mut h = Hit {
                index: usize::MAX,
                t: travel,
                w: ZERO,
            };
            self.tree.visit(
                0,
                ray,
                ray.d.map(f64::recip),
                eps * 0.01,
                false,
                Some(object),
                false,
                &mut h,
            );
            if h.index != usize::MAX {
                let tri = &self.tree.t[h.index];
                let [a, b, c] = tri.ids.map(|j| self.tree.v[j].p);
                let outward = unit(cross(sub(b, a), sub(c, a)));
                if dot(outward, ray.d) <= 0. {
                    return ZERO;
                }
                let p = add(ray.o, scale(ray.d, h.t));
                if let Some((exit, reflectance)) =
                    interface(scale(ray.d, -1.), scale(outward, -1.), ior)
                    && rng.next() >= reflectance
                {
                    let origin = add(p, scale(outward, eps));
                    // Trace incoming radiance on the other side including coloured occluders.
                    let mut incident = if let Some(env) = self.opt.environment {
                        let dir = self
                            .scene
                            .camera()
                            .pose
                            .rotation
                            .rotate(Vec3::new(exit).unwrap())
                            .unwrap()
                            .to_array();
                        env.sample_direction(dir).unwrap().map(f64::from)
                    } else {
                        self.scene.ambient_rgb().map(f64::from)
                    };
                    incident = mul(
                        incident,
                        self.visibility(Ray { o: origin, d: exit }, eps, f64::INFINITY),
                    );
                    for &(l, power) in &self.lights {
                        let d = unit(add(l, scale(rng.disk(l), self.opt.spread)));
                        let cosine = dot(outward, d);
                        if cosine > 0. {
                            incident = add(
                                incident,
                                scale(
                                    mul(
                                        power,
                                        self.visibility(Ray { o: origin, d }, eps, f64::INFINITY),
                                    ),
                                    cosine / PI,
                                ),
                            );
                        }
                    }
                    return mul(incident, throughput);
                }
                ray = Ray {
                    o: sub(p, scale(outward, eps)),
                    d: sub(ray.d, scale(outward, 2. * dot(outward, ray.d))),
                };
                distance = 0.;
                continue;
            }
            if !travel.is_finite() {
                return ZERO;
            }
            ray.o = add(ray.o, scale(ray.d, travel));
            distance += travel;
            // The shell is measured against the actual closest triangle on this solid.
            let thickness = skin.epidermis_depth as f64;
            let (scatter, absorb) = if distance <= thickness
                || self.tree.near_skin(0, object, ray.o, thickness * thickness)
            {
                outer
            } else {
                inner
            };
            // Sample a real or null event by expected surviving energy across RGB.
            let real = mul(throughput, scale(scatter, 1. / major));
            let null = mul(
                throughput,
                sub([1.; 3], scale(add(scatter, absorb), 1. / major)).map(|v| v.max(0.)),
            );
            let a = real.iter().sum::<f64>();
            let b = null.iter().sum::<f64>();
            if a + b <= 0. {
                return ZERO;
            }
            let prob = a / (a + b);
            if rng.next() >= prob {
                throughput = scale(null, 1. / (1. - prob));
                continue;
            }
            throughput = scale(real, 1. / prob);
            if step > 6 {
                let keep = throughput.into_iter().fold(0., f64::max).clamp(0.05, 0.95);
                if rng.next() >= keep {
                    return ZERO;
                }
                throughput = scale(throughput, 1. / keep);
            }
            ray.d = phase(ray.d, skin.anisotropy.into(), rng);
        }
        ZERO
    }
}
impl Bvh {
    fn near_skin(&self, id: usize, object: usize, p: V, r2: f64) -> bool {
        let node = &self.nodes[id];
        let q: V = std::array::from_fn(|i| p[i].clamp(node.lo[i], node.hi[i]));
        if dot(sub(p, q), sub(p, q)) > r2 {
            return false;
        }
        if node.left != 0 {
            return self.near_skin(node.left, object, p, r2)
                || self.near_skin(node.right, object, p, r2);
        }
        for t in &self.t[node.start..node.start + node.len] {
            if t.object != object {
                continue;
            }
            let [a, b, c] = t.ids.map(|j| self.v[j].p);
            let n = cross(sub(b, a), sub(c, a));
            let nn = dot(n, n);
            if nn == 0. || dot(n, sub(p, a)).powi(2) > r2 * nn {
                continue;
            }
            let mut inside = true;
            for (u, v) in [(a, b), (b, c), (c, a)] {
                let e = sub(v, u);
                let d = sub(p, u);
                if dot(cross(e, d), n) < 0. {
                    inside = false
                }
                let delta = sub(d, scale(e, (dot(d, e) / dot(e, e)).clamp(0., 1.)));
                if dot(delta, delta) <= r2 {
                    return true;
                }
            }
            if inside {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outer_shell_and_interior_follow_the_actual_solid() {
        let mut scene = super::super::tests::fixture();
        scene.meshes[0].source = MeshSource3d::Box { size: [1.; 3] };
        scene.materials[0].pbr = Some(PbrMaterial3d {
            skin: Some(SkinVolume3d {
                epidermis_depth: 0.01,
                epidermis_absorption: [0.; 3],
                dermis_absorption: [0.; 3],
                epidermis_scattering: [0.; 3],
                dermis_scattering: [0.; 3],
                anisotropy: 0.7,
            }),
            ior: 1.,
            ..Default::default()
        });
        let run = |scene: &Scene3d| {
            let state = super::super::tests::sample(scene);
            let opt = Settings::default();
            let world = World::new(&state, &opt).unwrap();
            assert!(world.tree.near_skin(0, 0, [0.25, 0.1, 0.495], 0.0001));
            assert!(!world.tree.near_skin(0, 0, [0.25, 0.1, 0.35], 0.0001));
            let mut rng = Rng(999);
            let mut sum = ZERO;
            for _ in 0..256 {
                sum = add(
                    sum,
                    world.skin_walk(
                        0,
                        [0.1, 0.2, 0.5],
                        [0., 0., 1.],
                        [0., 0., 1.],
                        0.000001,
                        &mut rng,
                    ),
                );
            }
            sum
        };
        let clear = run(&scene);
        assert!(clear.into_iter().all(|x| x > 0.));
        scene.materials[0]
            .pbr
            .as_mut()
            .unwrap()
            .skin
            .as_mut()
            .unwrap()
            .dermis_absorption = [0., 5., 30.];
        let dyed = run(&scene);
        assert!(dyed[0] > dyed[1] && dyed[2] == 0.);
        let skin = scene.materials[0]
            .pbr
            .as_mut()
            .unwrap()
            .skin
            .as_mut()
            .unwrap();
        skin.dermis_scattering = [6.; 3];
        skin.epidermis_scattering = [10.; 3];
        let scattered = run(&scene);
        assert_ne!(scattered, dyed);
        assert!(scattered[0] > 0.);
    }
}
