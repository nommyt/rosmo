//! Lens sampling, projection and GPU/CPU rendering for preview, tracking and delivery.
use crate::{
    color::{Grade, Lut},
    djmd::Rig,
    edit::Edit,
};
use glam::{Mat3, Quat, Vec2, Vec3};
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};
// Two square fisheyes packed horizontally. The decoded input depth is
// independent of the requested RGBA8 monitor or RGB48 master output.
#[derive(Clone)]
pub struct Frame {
    pub(crate) id: u64,
    pub(crate) p010: bool,
    pub(crate) data: Vec<u8>,
    // For independently decoded P010 tracks, each lens owns a full set
    // of planes. Otherwise data contains the original side-by-side image.
    pub(crate) right: Vec<u8>,
    pub side: usize,
    pub deep: bool,
}
impl Frame {
    pub(crate) fn fresh(&mut self) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.id = NEXT.fetch_add(1, Ordering::Relaxed);
    }
    pub(crate) fn bytes(&self) -> usize {
        self.data.len() + self.right.len()
    }
    fn plane(&self, p: Vec2, lens: usize, channel: Option<usize>) -> f32 {
        let n = self.side;
        let (data, pitch, origin) = if self.right.is_empty() {
            (&self.data, 2 * n, lens * n)
        } else {
            (if lens == 0 { &self.data } else { &self.right }, n, 0)
        };
        let word = |i: usize| (u16::from_le_bytes([data[i * 2], data[i * 2 + 1]]) >> 6) as f32;
        let (pt, offset, step) = if let Some(k) = channel {
            // Left-sited 4:2:0 samples share a column with every other luma
            // sample and lie between two rows. Never sample the other lens.
            let q = ((p - Vec2::new(0., 0.5)) * 0.5)
                .clamp(Vec2::ZERO, Vec2::splat(n as f32 * 0.5 - 1.001));
            (q, pitch * n + k, 2)
        } else {
            (p, 0, 1)
        };
        let base = origin + offset + step * pt.x as usize + pitch * pt.y as usize;
        let f = pt.fract();
        let row = |i| word(i) * (1. - f.x) + word(i + step) * f.x;
        row(base) * (1. - f.y) + row(base + pitch) * f.y
    }
    pub(crate) fn luma<const DEEP: bool>(&self, uv: Vec2, lens: usize) -> f32 {
        if self.p010 {
            let n = self.side as f32;
            let pt = (uv * n - 0.5).clamp(Vec2::ZERO, Vec2::splat(n - 1.001));
            (self.plane(pt, lens, None) - 64.) / 876.
        } else {
            self.sample::<DEEP>(uv, lens)
                .dot(Vec3::new(0.213, 0.715, 0.072))
        }
    }

    pub fn sample<const DEEP: bool>(&self, uv: Vec2, lens: usize) -> Vec3 {
        let n = self.side;
        let p = (uv * n as f32 - 0.5).clamp(Vec2::ZERO, Vec2::splat(n as f32 - 1.001));
        if self.p010 {
            let y = (self.plane(p, lens, None) - 64.) / 876.;
            let cb = (self.plane(p, lens, Some(0)) - 512.) / 896.;
            let cr = (self.plane(p, lens, Some(1)) - 512.) / 896.;
            return Vec3::new(
                y + 1.5748 * cr,
                y - 0.187324 * cb - 0.468124 * cr,
                y + 1.8556 * cb,
            );
        }
        let base = p.x as usize + n * (lens + 2 * p.y as usize);
        let f = p.fract();
        let read = |j: usize| {
            if DEEP {
                let v = |i: usize| u16::from_le_bytes([self.data[i], self.data[i + 1]]) as f32;
                Vec3::new(v(6 * j), v(6 * j + 2), v(6 * j + 4)) / 65535.
            } else {
                Vec3::new(
                    self.data[3 * j] as f32,
                    self.data[3 * j + 1] as f32,
                    self.data[3 * j + 2] as f32,
                ) / 255.
            }
        };
        let row = |i| read(i).lerp(read(i + 1), f.x);
        row(base).lerp(row(base + n * 2), f.y)
    }
    pub(crate) fn projected<const DEEP: bool>(&self, ray: Vec3, projection: f32) -> Vec3 {
        let uv = if projection < 0. {
            Vec2::new(ray.x.atan2(ray.y) / TAU, -ray.z.clamp(-1., 1.).asin() / PI) + 0.5
        } else {
            if ray.y <= 0. {
                return Vec3::ZERO;
            }
            let pt = Vec2::new(ray.x, -ray.z * projection) / (ray.y * 2.3835073) + 0.5;
            if pt.min_element() < 0. || pt.max_element() > 1. {
                return Vec3::ZERO;
            }
            pt
        };
        let lens = usize::from(uv.x >= 0.5);
        self.sample::<DEEP>(Vec2::new(2. * uv.x - lens as f32, uv.y), lens)
    }
    pub fn render(
        &self,
        rig: &Rig,
        f: usize,
        edit: &Edit,
        lut: Option<&Lut>,
        dims: (usize, usize),
    ) -> Vec<u8> {
        let flow = crate::flow::Flow::new(self, rig, edit.flow && dims.0 > 200);
        self.with_flow(rig, f, edit, lut, dims, &flow)
    }
    pub fn with_flow(
        &self,
        rig: &Rig,
        f: usize,
        edit: &Edit,
        lut: Option<&Lut>,
        dims: (usize, usize),
        flow: &crate::flow::Flow,
    ) -> Vec<u8> {
        let request = Render {
            frame: self,
            rig,
            f,
            e: edit,
            lut,
            dims,
            flow,
        };
        if dims.0 > 200
            && let Some(out) = crate::gpu::try_render(&request)
        {
            return out;
        }
        request.cpu()
    }
}
pub struct Render<'a> {
    pub frame: &'a Frame,
    pub rig: &'a Rig,
    pub f: usize,
    pub e: &'a Edit,
    pub lut: Option<&'a Lut>,
    pub dims: (usize, usize),
    pub flow: &'a crate::flow::Flow,
}
impl Render<'_> {
    pub fn cpu(&self) -> Vec<u8> {
        if self.frame.deep {
            self.draw::<true>()
        } else {
            self.draw::<false>()
        }
    }
    pub fn rotation(&self) -> Quat {
        self.view().0
    }
    // Resolve tracking, banking and camera effects once per output frame.
    pub(crate) fn view(&self) -> (Quat, f32) {
        let (rig, f, e) = (self.rig, self.f, self.e);
        let cam = e.framed(rig, f);
        (
            rig.pose(f, e.level) * crate::track::orientation(cam),
            e.lens(f).radius(cam[3]),
        )
    }
    // The virtual shutter moves through the current image only. Hold the
    // physical sensor pose fixed, so stabilization doesn't add blur.
    pub(crate) fn motion(&self, base: f32) -> Option<Mat3> {
        let e = self.e;
        if e.blur == 0 || (e.easing == 4 && e.connections.is_empty()) {
            return None;
        }
        let lo = self.f.saturating_sub(1).max(e.start);
        let hi = (self.f + 1).min(e.end.saturating_sub(1));
        if hi <= lo || e.crosses_hold(lo, hi) {
            return None;
        }
        let pose = self.rig.pose(self.f, e.level);
        let zoom = |f, cam: [f32; 4]| e.lens(f).radius(cam[3]);
        let matrix = |f| {
            let cam = e.framed(self.rig, f);
            let z = if e.format == 3 {
                1.
            } else {
                zoom(f, cam) / base
            };
            Mat3::from_quat(pose * crate::track::orientation(cam))
                * Mat3::from_diagonal(Vec3::new(z, 1., z))
        };
        let shutter = match e.blur {
            1 => 0.25,
            2 => 0.5,
            _ => 1.,
        };
        let delta = (matrix(hi) - matrix(lo)) * (shutter / (hi - lo) as f32);
        (!delta.abs_diff_eq(Mat3::ZERO, 1e-6)).then_some(delta)
    }
    fn draw<const DEEP: bool>(&self) -> Vec<u8> {
        let (rig, f, e, lut, (w, h)) = (self.rig, self.f, self.e, self.lut, self.dims);
        let lens = e.lens(f);
        let (rotation, radius) = self.view();
        let rot = Mat3::from_quat(rotation);
        let motion = self.motion(radius);
        let mats = rig.lenses.each_ref().map(|l| Mat3::from_quat(l.rotation));
        let grade = Grade::new(e, lut);
        let table = crate::color::compiled(e, lut);
        let zoom = 2. * radius / w as f32;
        let stride = if DEEP { 6 } else { 4 };
        let mut buf = vec![0; w * h * stride];
        let pano = e.format == 3;
        let meridians: Vec<_> = if pano {
            (0..w)
                .map(|x| (((x as f32 + 0.5) / w as f32 - 0.5) * TAU).sin_cos())
                .collect()
        } else {
            vec![]
        };
        buf.par_chunks_mut(w * stride)
            .enumerate()
            .for_each(|(y, row)| {
                let v = h as f32 * 0.5 - y as f32 - 0.5;
                let (z, r) = (v * PI / h as f32).sin_cos();
                for (x, dst) in row.chunks_exact_mut(stride).enumerate() {
                    let ray = if pano {
                        let (s, c) = meridians[x];
                        Vec3::new(s * r, c * r, z)
                    } else {
                        let u = x as f32 + 0.5 - w as f32 * 0.5;
                        let scale = lens.lens_scale(2. * u / w as f32, 2. * v / h as f32) * zoom;
                        lens.ray(u * scale.x, v * scale.y)
                    };
                    let sample = |body: Vec3| {
                        let mut pixel = Vec3::ZERO;
                        let mut weight = 0.;

                        let color = if rig.projection != 0. {
                            self.frame.projected::<DEEP>(body, rig.projection)
                        } else {
                            let (off, seam, bias) = self.flow.correction(body);
                            let rays = [body - off, body + off];
                            for (j, m) in mats.iter().enumerate() {
                                // Outside the feather only one lens contributes. Reject
                                // the other ray before the trigonometric projection.
                                let blended = !self.flow.0.is_empty();
                                let weight_at_cut = if blended {
                                    let t = (0.5
                                        + (body.y - seam) * if j == 0 { -80. } else { 80. })
                                    .clamp(0., 1.);
                                    t * t * (3. - 2. * t)
                                } else {
                                    1.
                                };
                                if weight_at_cut == 0. {
                                    continue;
                                }
                                let dir = *m * rays[j];
                                let (uv, lens_weight) = rig.lenses[j].project(dir.normalize());
                                let a = if blended { weight_at_cut } else { lens_weight };
                                if a > 0. {
                                    let adjust = if j == 0 { -bias } else { bias };
                                    pixel += (self.frame.sample::<DEEP>(uv, j) + adjust) * a;
                                    weight += a
                                }
                            }
                            pixel / weight.max(1e-6)
                        };
                        table
                            .as_ref()
                            .map_or_else(|| grade.apply(color), |l| l.apply(color))
                    };
                    let center = rot * ray;
                    let rgb = if let Some(m) = motion {
                        let step = m * ray * 0.2;
                        (-2..=2)
                            .map(|i| sample((center + step * i as f32).normalize()))
                            .sum::<Vec3>()
                            * 0.2
                    } else {
                        sample(center.normalize())
                    };
                    if DEEP {
                        for (out, c) in dst.as_chunks_mut::<2>().0.iter_mut().zip(rgb.to_array()) {
                            out.copy_from_slice(&((c * 65535. + 0.5) as u16).to_le_bytes());
                        }
                    } else {
                        dst.copy_from_slice(&[
                            (rgb.x * 255. + 0.5) as u8,
                            (rgb.y * 255. + 0.5) as u8,
                            (rgb.z * 255. + 0.5) as u8,
                            255,
                        ])
                    }
                }
            });
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn left_sited_yuv_preserves_levels_and_lens_edges() {
        let mut data = vec![];
        for row in 0..6 {
            for x in 0..8 {
                let code: u16 = if row < 4 {
                    if x < 4 { 64 } else { 940 }
                } else {
                    512
                };
                data.extend_from_slice(&(code << 6).to_le_bytes());
            }
        }
        let f = Frame {
            data,
            right: vec![],
            side: 4,
            p010: true,
            deep: false,
            id: 1,
        };
        for p in [Vec2::ZERO, Vec2::splat(0.5), Vec2::ONE] {
            assert!(f.sample::<false>(p, 0).length() < 1e-5);
            assert!((f.sample::<false>(p, 1) - Vec3::ONE).length() < 1e-5);
        }
    }
}
