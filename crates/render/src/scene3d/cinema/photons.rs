//! Forward photon transport from finite-angle directional lights onto diffuse receivers.
use super::*;
impl World<'_> {
    fn material(&self, object: usize) -> PbrMaterial3d {
        self.scene.source().materials[self.scene.objects()[object].material_index]
            .pbr
            .unwrap_or_default()
    }
    // Sample the first interface by projected area, then follow reflection/refraction in 3D.
    pub(super) fn caustics(&self, pixels: &mut [Pixel]) {
        if self.opt.bounces == 0 {
            return;
        }
        let mut candidates = Vec::new();
        let mut area = 0.;
        for (i, tri) in self.tree.t.iter().enumerate() {
            if !tri.shadow || self.material(tri.object).transmission <= 0. {
                continue;
            }
            let [a, b, c] = tri.ids.map(|j| self.tree.v[j].p);
            let normal = cross(sub(b, a), sub(c, a));
            let size = dot(normal, normal).sqrt() * 0.5;
            if size > 0. {
                area += size;
                candidates.push((area, i));
            }
        }
        if candidates.is_empty() {
            return;
        }
        let mut rng = Rng(self.opt.seed ^ 0xa731bf921);
        let count = pixels.len().clamp(8192, 131072);
        for &(light, power) in &self.lights {
            // The directional emission disk is shared by every photon.
            let axes = Rng::disk_axes(light);
            for j in 0..count {
                let pick = (j as f64 + rng.next()) * area / count as f64;
                let k = candidates
                    .partition_point(|&(s, _)| s < pick)
                    .min(candidates.len() - 1);
                let index = candidates[k].1;
                let tri = &self.tree.t[index];
                let [a, b, c] = tri.ids.map(|id| self.tree.v[id].p);
                let g = unit(cross(sub(b, a), sub(c, a)));
                let l = unit(add(light, scale(rng.sample_disk(axes), self.opt.spread)));
                let cosine = dot(g, l);
                if cosine <= 0. {
                    continue;
                }
                let u = rng.next().sqrt();
                let v = rng.next();
                let w = [1. - u, u * (1. - v), u * v];
                let point = add(add(scale(a, w[0]), scale(b, w[1])), scale(c, w[2]));
                let eps = 1e-6 * point[2].abs().max(1.);
                // The launch check consumes only a visibility bit. Later
                // refractions still need the closest intersection.
                if self.tree.blocked(
                    Ray {
                        o: add(point, scale(g, eps)),
                        d: l,
                    },
                    eps,
                ) {
                    continue;
                }
                let mut flux = scale(power, cosine * area / count as f64);
                let mut ray = Ray {
                    o: point,
                    d: scale(l, -1.),
                };
                let mut hit = Hit { index, t: 0., w };
                let mut absorption = ZERO;
                for _ in 0..self.opt.bounces.min(10) {
                    let tri = &self.tree.t[hit.index];
                    let mat = self.material(tri.object);
                    let vs = tri.ids.map(|i| self.tree.v[i]);
                    let [a, b, c] = vs.map(|v| v.p);
                    let g = unit(cross(sub(b, a), sub(c, a)));
                    let interp = |f: fn(Vertex) -> V| {
                        (0..3).fold(ZERO, |v, i| add(v, scale(f(vs[i]), hit.w[i])))
                    };
                    let p = add(ray.o, scale(ray.d, hit.t));
                    flux = mul(flux, beer(absorption, hit.t));
                    let enter = dot(g, ray.d) < 0.;
                    if mat.transmission <= 0. {
                        if enter && mat.metallic < 1. {
                            let radiance = scale(
                                mul(flux, interp(|x| x.base)),
                                (1. - mat.metallic as f64) / PI,
                            );
                            self.deposit(p, g, tri.object + 1, radiance, pixels);
                        }
                        break;
                    }
                    let face = if enter { g } else { scale(g, -1.) };
                    let mut n = unit(interp(|x| x.n));
                    if dot(n, face) < 0. {
                        n = scale(n, -1.)
                    }
                    n = unit(add(n, scale(rng.disk(n), (mat.roughness as f64).powi(2))));
                    let eye = scale(ray.d, -1.);
                    if dot(n, eye) <= 0. {
                        n = face
                    }
                    let eta = if enter {
                        1. / mat.ior as f64
                    } else {
                        mat.ior as f64
                    };
                    let mut d = sub(scale(n, 2. * dot(n, eye)), eye);
                    if let Some((refracted, f)) = interface(eye, n, eta)
                        && rng.next() >= f
                    {
                        d = refracted;
                        if dot(d, face) >= 0. {
                            break;
                        }
                        absorption = if enter {
                            mat.absorption_rgb.map(f64::from)
                        } else {
                            ZERO
                        };
                        flux = scale(flux, (mat.transmission * (1. - mat.metallic)) as f64);
                    } else if dot(d, face) <= 0. {
                        break;
                    }
                    ray = Ray {
                        o: add(p, scale(d, eps)),
                        d,
                    };
                    let Some(next) = self.tree.trace(ray, eps, f64::INFINITY, true) else {
                        break;
                    };
                    hit = next;
                }
            }
        }
    }
    // A normalized cone kernel in receiver space. Reject unrelated surfaces and occluded deposits.
    fn deposit(&self, p: V, n: V, group: usize, energy: V, pixels: &mut [Pixel]) {
        let Some((x, y, step)) = self.project(p) else {
            return;
        };
        let [w, h] = self.scene.size().map(|x| x as i32);
        let radius = 3.5 * step;
        let norm = 3. / (PI * radius * radius);
        for j in (y as i32 - 4).max(0)..=(y as i32 + 4).min(h - 1) {
            for i in (x as i32 - 4).max(0)..=(x as i32 + 4).min(w - 1) {
                let pixel = &mut pixels[(j * w + i) as usize];
                if pixel.group != group || dot(pixel.n, n) < 0.8 {
                    continue;
                }
                let dist = sub(self.unproject(i as f64 + 0.5, j as f64 + 0.5, pixel.z), p);
                let d = dot(dist, dist).sqrt();
                if d < radius {
                    pixel.diff = add(pixel.diff, scale(energy, norm * (1. - d / radius)))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glass_focus_is_coloured_and_cannot_leak_to_another_object() {
        let mut s = super::super::tests::fixture();
        s.width = 96;
        s.height = 96;
        s.camera.projection = Projection3d::Orthographic { vertical_span: 3. };
        s.meshes[0].source = MeshSource3d::UvSphere {
            radius: 0.5,
            longitudes: 48,
            latitudes: 24,
        };
        s.objects[0].transform.translation = [0., 0., -3.];
        s.objects[0].casts_shadow = true;
        s.materials[0].pbr = Some(PbrMaterial3d {
            transmission: 1.,
            roughness: 0.,
            absorption_rgb: [0., 0.5, 3.],
            ..Default::default()
        });
        let mut floor = s.objects[0].clone();
        floor.id = "screen".into();
        floor.mesh = "wall".into();
        floor.material = s.materials[1].id.clone();
        floor.transform.translation = [0., 0., -3.85];
        s.objects.push(floor);
        s.meshes.push(Mesh3d {
            id: "wall".into(),
            source: MeshSource3d::Box {
                size: [4., 4., 0.2],
            },
        });
        let state = super::super::tests::sample(&s);
        let opt = Settings {
            bounces: 6,
            spread: 0.,
            ..Default::default()
        };
        let mut world = World::new(&state, &opt).unwrap();
        world.lights.push(([0., 0., 1.], [1.; 3]));
        #[cfg(feature = "gpu")]
        if cache_tag() != "cinema-linear-v2" {
            // Integer photon deposits and both diffusion passes must survive a repeat dispatch.
            let first = compute::render(&world, None, true).unwrap().0;
            let second = compute::render(&world, None, true).unwrap().0;
            assert_eq!(first, second);
            assert!(
                first
                    .iter()
                    .all(|p| p[3] == 1. && p.iter().all(|c| c.is_finite()))
            );
            assert!(first.iter().any(|p| p[0] > 0.01));
        }
        let mut image = vec![
            Pixel {
                group: 2,
                z: 3.75,
                n: [0., 0., 1.],
                ..Default::default()
            };
            96 * 96
        ];
        image[48 * 96 + 48].group = 1;
        world.caustics(&mut image);
        let hot = image[48 * 96 + 47].diff;
        assert!(hot[0] > hot[1] && hot[1] > hot[2] && hot[0] > 1., "{hot:?}");
        assert_eq!(image[48 * 96 + 48].diff, ZERO);
        assert!(hot[0] > image[48 * 96 + 36].diff[0] * 2.);
    }
}
