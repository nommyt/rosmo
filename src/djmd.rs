//! Read the subset of DJI's protobuf track needed for geometric correction.
//! Field mapping and calibration conventions adapted from ezshrimps/osvcut
//! (Apache-2.0). See THIRD_PARTY.md. Unknown fields are skipped.
use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec2, Vec3};
use std::f32::consts::FRAC_PI_2;

use prost::Message;

// A minimal projection of the DJI messages. Repeated frame records also
// allow decoding a sequence of concatenated packets from the FFmpeg fallback.
#[derive(Message, Clone)]
struct Metadata {
    #[prost(message, optional, tag = "2")]
    stream: Option<Stream>,
    #[prost(message, repeated, tag = "3")]
    frames: Vec<FrameMeta>,
}
#[derive(Message, Clone)]
struct Stream {
    #[prost(message, optional, tag = "6")]
    calibration: Option<Calibration>,
}
#[derive(Message, Clone)]
struct Calibration {
    #[prost(message, optional, tag = "1")]
    left: Option<Optics>,
    #[prost(message, optional, tag = "2")]
    right: Option<Optics>,
}
#[derive(Message, Clone)]
struct FrameMeta {
    #[prost(message, optional, tag = "2")]
    camera: Option<Camera>,
}
#[derive(Message, Clone)]
struct Camera {
    #[prost(message, optional, tag = "9")]
    pose: Option<Rotation>,
}
#[derive(Message, Clone)]
struct Rotation {
    #[prost(float, tag = "1")]
    w: f32,
    #[prost(float, tag = "2")]
    x: f32,
    #[prost(float, tag = "3")]
    y: f32,
    #[prost(float, tag = "4")]
    z: f32,
}
impl Rotation {
    fn unit(self) -> Option<Quat> {
        let q = Quat::from_xyzw(self.x, self.y, self.z, self.w);
        (0.9..1.1)
            .contains(&q.length_squared())
            .then(|| q.normalize())
    }
}
#[derive(Message, Clone)]
struct Optics {
    #[prost(float, optional, tag = "1")]
    fx: Option<f32>,
    #[prost(float, optional, tag = "2")]
    fy: Option<f32>,
    #[prost(float, optional, tag = "3")]
    cx: Option<f32>,
    #[prost(float, optional, tag = "4")]
    cy: Option<f32>,
    #[prost(float, optional, tag = "5")]
    k1: Option<f32>,
    #[prost(float, optional, tag = "6")]
    k2: Option<f32>,
    #[prost(float, optional, tag = "7")]
    k3: Option<f32>,
    #[prost(float, optional, tag = "8")]
    k4: Option<f32>,
    #[prost(float, optional, tag = "10")]
    width: Option<f32>,
    #[prost(float, optional, tag = "11")]
    height: Option<f32>,
    #[prost(float, optional, tag = "15")]
    k5: Option<f32>,

    #[prost(message, optional, tag = "28")]
    rotation: Option<Rotation>,
}

#[derive(Debug)]
pub struct Lens {
    pub rotation: Quat,
    pub focal: Vec2,
    pub center: Vec2,
    pub k: [f32; 5],
}
impl Lens {
    fn parse(b: Optics) -> Option<Self> {
        let grid = Vec2::new(b.width.unwrap_or(3840.), b.height.unwrap_or(3840.));
        if !grid.is_finite() || grid.min_element() <= 0. {
            return None;
        }
        let focal = Vec2::new(b.fx?, b.fy?) / grid;
        let center = Vec2::new(b.cx?, b.cy?) / grid;
        let k = [b.k1?, b.k2?, b.k3?, b.k4?, b.k5.unwrap_or_default()];
        if !focal.is_finite() || !center.is_finite() || !k.iter().all(|v| v.is_finite()) {
            return None;
        }
        Some(Self {
            focal,
            center,
            k,
            rotation: b.rotation?.unit()?,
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
    gyro: bool,
    poses: Vec<Quat>,
    headings: Vec<f32>,
}
impl Rig {
    pub fn single(aspect: f32) -> Self {
        Self {
            projection: if aspect == 2. { -1. } else { aspect },
            gyro: false,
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
        let data = Metadata::decode(data)?;
        let calibration = data
            .stream
            .and_then(|s| s.calibration)
            .context("Missing Osmo 360 calibration")?;
        let lens = |o: Option<Optics>| {
            o.and_then(Lens::parse)
                .context("Missing Osmo 360 lens calibration")
        };
        let lenses = [lens(calibration.left)?, lens(calibration.right)?];
        let mut poses = Vec::with_capacity(data.frames.len());
        let mut gyro = false;
        for frame in data.frames {
            let q = frame.camera.and_then(|c| c.pose).and_then(Rotation::unit);
            gyro |= q.is_some();
            let q = q
                .or_else(|| poses.last().copied())
                .unwrap_or(Quat::IDENTITY);
            poses.push(q);
        }
        ensure!(!poses.is_empty(), "No DJI motion samples");
        Ok(Self {
            projection: 0.,
            lenses,
            strip: Default::default(),
            gyro,
            poses,
            headings: vec![],
        })
    }
    pub fn has_gyro(&self) -> bool {
        self.gyro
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
