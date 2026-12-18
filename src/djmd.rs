//! Read the subset of DJI's protobuf track needed for geometric correction.
//! Field mapping and calibration conventions adapted from ezshrimps/osvcut
//! (Apache-2.0). See THIRD_PARTY.md. Unknown fields are skipped.
use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec2, Vec3};
use std::f32::consts::FRAC_PI_2;

fn varint(src: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let b = src.split_off_first()?;
        value |= ((b & 127) as u64) << shift;
        if b < &128 {
            return Some(value);
        }
    }
    None
}

fn fields(mut data: &[u8]) -> impl Iterator<Item = (u64, &[u8])> {
    std::iter::from_fn(move || {
        let tag = varint(&mut data)?;
        let size = match tag & 7 {
            0 => {
                let orig = data;
                varint(&mut data)?;
                return Some((tag >> 3, &orig[..orig.len() - data.len()]));
            }
            1 => 8,
            2 => usize::try_from(varint(&mut data)?).ok()?,
            5 => 4,
            _ => return None,
        };
        Some((tag >> 3, data.split_off(..size)?))
    })
}
fn get<'a>(mut data: &'a [u8], path: &[u64]) -> Option<&'a [u8]> {
    for id in path {
        data = fields(data).find(|(tag, _)| tag == id)?.1;
    }
    Some(data)
}
fn float(data: &[u8], id: u64) -> Option<f32> {
    let v = f32::from_le_bytes(get(data, &[id])?.try_into().ok()?);
    v.is_finite().then_some(v)
}
fn rotation(data: &[u8]) -> Option<Quat> {
    let v = |i| float(data, i).unwrap_or(0.);
    let q = Quat::from_xyzw(v(2), v(3), v(4), v(1));
    (0.9..1.1)
        .contains(&q.length_squared())
        .then(|| q.normalize())
}

#[derive(Debug)]
pub struct Lens {
    pub rotation: Quat,
    pub focal: Vec2,
    pub center: Vec2,
    pub k: [f32; 5],
}
impl Lens {
    fn parse(b: &[u8]) -> Option<Self> {
        let f = |i| float(b, i);
        let grid = Vec2::new(f(10).unwrap_or(3840.), f(11).unwrap_or(3840.));
        if grid.min_element() <= 0. {
            return None;
        }
        Some(Self {
            focal: Vec2::new(f(1)?, f(2)?) / grid,
            center: Vec2::new(f(3)?, f(4)?) / grid,
            k: [f(5)?, f(6)?, f(7)?, f(8)?, f(15).unwrap_or(0.)],
            rotation: rotation(get(b, &[28])?)?,
        })
    }

    // Normalized image coordinates and smooth confidence across the overlap.
    pub fn project(&self, ray: Vec3) -> (Vec2, f32) {
        if ray.z < -0.075 {
            return (Vec2::ZERO, 0.);
        }
        let radial = ray.truncate().length();
        let angle = radial.atan2(ray.z);
        let x = angle * angle;
        let [a, b, c, d, e] = self.k;
        let r = angle * (1. + x * (a + x * (b + x * (c + x * (d + x * e)))));
        let uv = self.center + self.focal * ray.truncate() * (r / radial.max(1e-8));
        let t = ((FRAC_PI_2 + 0.054 - angle) / 0.108).clamp(0., 1.);
        (uv, t * t * (3. - 2. * t))
    }
}

#[derive(Debug)]
pub struct Rig {
    /// Zero for dual fisheyes, -1 for equirectangular, aspect for perspective.
    pub projection: f32,
    pub(crate) lenses: [Lens; 2],
    pub(crate) strip: std::sync::OnceLock<crate::flow::Strip>,
    poses: Vec<Quat>,
    headings: Vec<f32>,
}
impl Rig {
    pub fn single(aspect: f32) -> Self {
        Self {
            projection: if aspect == 2. { -1. } else { aspect },
            poses: vec![Quat::IDENTITY],
            headings: vec![0.],
            strip: Default::default(),
            lenses: std::array::from_fn(|_| Lens {
                rotation: Quat::IDENTITY,
                center: Vec2::ZERO,
                focal: Vec2::ONE,
                k: [0.; 5],
            }),
        }
    }
    pub fn parse(data: &[u8]) -> Result<Self> {
        let lens = |i| {
            get(data, &[2, 6, i])
                .and_then(Lens::parse)
                .context("Missing Osmo 360 lens calibration")
        };
        let lenses = [lens(1)?, lens(2)?];
        let mut poses = vec![];
        for (_, frame) in fields(data).filter(|(id, _)| *id == 3) {
            let q = get(frame, &[2, 9])
                .and_then(rotation)
                .or_else(|| poses.last().copied())
                .unwrap_or(Quat::IDENTITY);
            poses.push(q);
        }
        ensure!(!poses.is_empty(), "No DJI motion samples");
        Ok(Self {
            projection: 0.,
            lenses,
            strip: Default::default(),
            poses,
            headings: vec![],
        })
    }
    pub fn stabilize(&mut self, fps: f32) {
        let mut last = 0.;
        let raw: Vec<_> = self
            .poses
            .iter()
            .map(|&q| {
                let v = align(q) * Vec3::Y;
                // When looking straight up/down the projected yaw is undefined.
                if v.truncate().length_squared() > 0.01 {
                    let delta = v.x.atan2(v.y) - last;
                    last += delta.sin().atan2(delta.cos());
                }
                last
            })
            .collect();
        self.headings = steady_heading(&raw, fps);
    }
    // Offset of the leveled view relative to the first-frame world basis.
    pub fn bearing(&self, f: usize, level: u8) -> f32 {
        if level != 1 {
            return 0.;
        }
        let initial = align(self.poses[0]) * Vec3::Y;
        (self.headings[f.min(self.headings.len() - 1)] - initial.x.atan2(initial.y)).to_degrees()
    }
    pub fn pose(&self, frame: usize, level: u8) -> Quat {
        if level == 0 {
            return Quat::IDENTITY;
        }
        let i = frame.min(self.poses.len() - 1);
        let yaw = if level == 2 {
            let initial = align(self.poses[0]) * Vec3::Y;
            initial.x.atan2(initial.y)
        } else {
            self.headings[i]
        };
        align(self.poses[i]).inverse() * Quat::from_rotation_z(-yaw)
    }
}

// Conjugate IMU rotations into lens coordinates.
fn align(q: Quat) -> Quat {
    Quat::from_xyzw(q.y, q.x, -q.z, q.w)
}

// A short, symmetric low pass rejects bumps. Hold direction inside a
// deadband. Ease through sustained pans, including across the ±π boundary.
// Precompute once so random seeks give the same attitude as playback.
fn steady_heading(raw: &[f32], fps: f32) -> Vec<f32> {
    let first = (0.17 * fps).round().clamp(1., raw.len() as f32) as usize;
    let mut anchor = raw[..first].iter().sum::<f32>() / first as f32;
    let radius = (fps * 0.36).round().max(1.) as usize;
    let smooth = |v: &[f32], i: usize| {
        let mut sum = 0.;
        let mut w = 0.;
        let a = i.saturating_sub(radius);
        let b = (i + radius + 1).min(v.len());
        for (k, &x) in v[a..b].iter().enumerate() {
            let weight = (radius + 1 - i.abs_diff(k + a)) as f32;
            sum += x * weight;
            w += weight
        }
        sum / w
    };
    let mut moving = false;
    let mut path = Vec::with_capacity(raw.len());
    for i in 0..raw.len() {
        let goal = smooth(raw, i);
        let delta = goal - anchor;
        if delta.abs() > 10f32.to_radians() {
            moving = true
        }
        if moving {
            anchor += delta * (1. - (-8. / fps).exp());
            if delta.abs() < 0.4f32.to_radians() {
                moving = false
            }
        }
        path.push(anchor)
    }
    (0..path.len()).map(|i| smooth(&path, i)).collect()
}

#[test]
fn hold_sway_follow_turn() {
    let mut x: Vec<_> = (0..120).map(|i| 0.1 * (i as f32 * 0.4).sin()).collect();
    x.extend((0..90).map(|i| i as f32 / 90.));
    x.extend([1.; 60]);
    let y = steady_heading(&x, 30.);
    assert!((y[5] - y[100]).abs() < 0.001);
    assert!((y[260] - 1.).abs() < 0.02);
    assert!(y.windows(2).all(|p| (p[1] - p[0]).abs() < 0.035));
}

#[test]
fn truncated_metadata_is_rejected() {
    for bad in [
        &[0x12, 0xff, 0xee][..],
        &[0; 20],
        &[0xff; 22],
        &[0x12, 1, 0xff],
    ] {
        assert!(Rig::parse(bad).is_err())
    }
}
