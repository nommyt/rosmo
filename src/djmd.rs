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
    pub(crate) fps: f32,
    pub(crate) lenses: [Lens; 2],
    pub(crate) strip: std::sync::OnceLock<crate::flow::Strip>,
    pub(crate) luma_plan: std::sync::OnceLock<crate::flow::LumaPlan>,
    gyro: bool,
    poses: Vec<Quat>,
    headings: Vec<f32>,
    smooth: Vec<f32>,
}
impl Rig {
    pub fn single(aspect: f32) -> Self {
        Self::single_at_rate(aspect, 30.)
    }
    pub(crate) fn single_at_rate(aspect: f32, fps: f32) -> Self {
        Self {
            fps,
            projection: if aspect == 2. { -1. } else { aspect },
            gyro: false,
            poses: vec![Quat::IDENTITY],
            headings: vec![0.],
            smooth: vec![0.],
            strip: Default::default(),
            luma_plan: Default::default(),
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
            fps: 30.,
            lenses,
            strip: Default::default(),
            luma_plan: Default::default(),
            gyro,
            poses,
            headings: vec![],
            smooth: vec![],
        })
    }
    pub fn has_gyro(&self) -> bool {
        self.gyro
    }
    pub fn stabilize(&mut self, fps: f32) {
        self.fps = fps;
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
        self.smooth = smooth_heading(&raw, &self.headings, fps);
    }
    // Offset of the leveled view relative to the first-frame world basis.
    pub fn bearing(&self, f: usize, level: u8) -> f32 {
        if !matches!(level, 1 | 3) {
            return 0.;
        }
        let initial = align(self.poses[0]) * Vec3::Y;
        let path = if level == 3 {
            &self.smooth
        } else {
            &self.headings
        };
        (path[f.min(path.len() - 1)] - initial.x.atan2(initial.y)).to_degrees()
    }
    pub fn pose(&self, frame: usize, level: u8) -> Quat {
        if level == 0 {
            return Quat::IDENTITY;
        }
        let i = frame.min(self.poses.len() - 1);
        let yaw = if level == 2 {
            let initial = align(self.poses[0]) * Vec3::Y;
            initial.x.atan2(initial.y)
        } else if level == 3 {
            self.smooth[i]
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

// A long, slightly trailing window keeps the lens moving through a carve
// when the rider glances to the side. Only filter the unwrapped heading.
// Gravity correction still uses the measured attitude at this exact frame.
fn smooth_heading(raw: &[f32], held: &[f32], fps: f32) -> Vec<f32> {
    if held.iter().all(|v| (*v - held[0]).abs() < 1e-4) {
        return held.to_vec();
    }
    // A fast glance is a weaker indication of travel direction than
    // a sustained turn. Keep a floor so continuous spins still contribute.
    let step = (fps / 30.).round().max(1.) as usize;
    // Give a little more influence to the ends of turns, where the
    // heading curves but angular velocity is low. Use symmetric taps at
    // fixed times so a steady sweep produces no extra weight at any fps.
    let curvature = |i: usize| {
        // Truncating the stencil manufactures a bend at a clip boundary.
        // Fade in the curvature term only once both sides are available.
        let support = 4. * fps / 30.;
        let coverage = (i.min(raw.len() - 1 - i) as f32 / support - 1.).clamp(0., 1.);
        if coverage == 0. {
            return (0., 0., 0.);
        }
        // A sharp gyro jump can leave a false stationary peak on
        // either side. Clear the turn bonus across its whole stencil.
        let radius = support.ceil() as usize;
        let peak = raw[i - radius..=i + radius]
            .windows(2)
            .map(|p| (p[1] - p[0]).abs())
            .fold(0f32, f32::max)
            * fps;
        let stable = ((480f32.to_radians() - peak) / 180f32.to_radians()).clamp(0., 1.);
        let at = |n: f32| {
            let f = (i as f32 + n * fps / 30.).clamp(0., (raw.len() - 1) as f32);
            let j = f as usize;
            raw[j] - raw[i] + (raw[(j + 1).min(raw.len() - 1)] - raw[j]) * f.fract()
        };
        // Two symmetric raised cosines share their samples. The
        // shorter one distinguishes the apex of a tight carve from a
        // nearby correction. Both reject sudden jumps in the stencil.
        let pair = |n| at(n) + at(-n);
        let [a, b, c, d] = [pair(1.), pair(2.), pair(3.), pair(4.)];
        let wide = (1.809017 * a + 1.309017 * b + 0.690983 * c + 0.190983 * d) / 10.;
        let short = (1.7071068 * a + b + 0.29289323 * c) / 8.;
        let score = |bend: f32, noise: f32| {
            let small = (bend / noise.to_radians()).powi(2);
            let large = (bend / 1.5f32.to_radians()).powi(2);
            coverage * stable * small / ((1. + small) * (1. + large))
        };
        // A quiet moment within a steady sweep is different from a
        // reversal. Compare headings 100 ms to either side of the apex.
        // Both must lie on the same side, with the jump guard above.
        let strength = |angle: f32| {
            let v = angle / 0.4f32.to_radians();
            v / (1. + v * v).sqrt()
        };
        let reversal = (strength(at(-3.)) * strength(at(3.))).max(0.);
        (
            score(wide, 0.14),
            score(short, 0.10),
            coverage * stable * reversal,
        )
    };
    let confidence: Vec<_> = (0..raw.len())
        .map(|i| {
            let lo = i.saturating_sub(step);
            let hi = (i + step).min(raw.len() - 1);
            let velocity = (raw[hi] - raw[lo]) * fps / (hi - lo).max(1) as f32;
            let rate = velocity / 90f32.to_radians();
            let (wide, short, reversal) = curvature(i);
            let weight = |turn: f32| {
                let settled = (0.1 + 0.9 / (1. + rate * rate)) * (1. + turn / (1. + rate * rate));
                0.08 + settled.powi(3)
            };
            // Prefer the short estimate only as the camera settles
            // near a reversal. While panning keep the wider support so
            // vibration doesn't pull the view off the travel direction.
            let at_rest = 1. / (1. + (velocity / 4f32.to_radians()).powi(2));
            let moving = weight(wide);
            // A short pause inside a longer turn is more informative
            // than a stationary wobble. Compare the unwrapped heading
            // across 400 ms, tapering to the available symmetric span.
            let span = (0.2 * fps).round().max(1.) as usize;
            let r = span.min(i).min(raw.len() - 1 - i);
            let sweep = (raw[i + r] - raw[i - r]) * fps / (2 * span) as f32;
            let progress = 1. - 1. / (1. + (sweep / 4f32.to_radians()).powi(2));
            let apex = weight((1.25 + 0.375 * progress) * short);
            let base = moving + at_rest * (apex - moving);
            base * (1. + 0.4 * at_rest * reversal)
        })
        .collect();
    // A raised cosine has zero slope at both ends of its support.
    // Use fractional-frame phase to keep lag consistent between frame rates.
    let filter = |seconds: f32, delay: f32, robust: bool| {
        let span = (seconds * fps).max(1.);
        let radius = span.ceil() as usize + 1;
        let lag = delay * fps;
        // Broaden the shoulders of the slow window without extending
        // its tails into the next carve. The symmetric sin² term keeps
        // both the centroid and the zero-slope endpoints intact.
        let weights: Vec<_> = (0..=2 * radius)
            .map(|k| {
                let phase = k as f32 - radius as f32 + lag.fract();
                let c = (std::f32::consts::PI * (phase / span).clamp(-1., 1.)).cos();
                if robust {
                    (1. + c) * (1. + 0.2 * (1. - c))
                } else {
                    1. + c
                }
            })
            .collect();
        (0..raw.len())
            .map(|i| {
                let mut acc = 0.;
                let mut sum = 0.;
                for (k, &w) in weights.iter().enumerate() {
                    let j = (i + k)
                        .saturating_sub(radius + lag as usize)
                        .min(raw.len() - 1);
                    let w = if robust { w * confidence[j] } else { w };
                    sum += w;
                    acc += (raw[j] - raw[i]) * w;
                }
                raw[i] + acc / sum
            })
            .collect::<Vec<_>>()
    };
    let slow = filter(2.5, 0.54, true);
    let fast = filter(0.56, 0., false);
    // A long filter alone can point backwards during spins. Limit lag
    // smoothly against a shorter path, without snapping to a gyro spike.
    slow.iter()
        .zip(fast)
        .map(|(&s, f)| {
            let d = s - f;
            let excess = (d.abs() - 20f32.to_radians()).max(0.);
            let knee = 10f32.to_radians();
            s - d.signum() * (excess - knee * (excess / knee).tanh())
        })
        .collect()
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

#[test]
fn smooth_preserves_holds_and_limits_lag_through_spins() {
    let held = vec![0.2; 240];
    assert_eq!(smooth_heading(&vec![0.; 240], &held, 30.), held);
    let spin: Vec<_> = (0..240).map(|i| (i as f32 * 6.).to_radians()).collect();
    let path = smooth_heading(&spin, &spin, 30.);
    for i in 30..210 {
        assert!((path[i] - spin[i]).abs() <= 30.01_f32.to_radians());
        assert!((path[i] - path[i - 1]).to_degrees().abs() < 6.1);
    }
}

#[test]
fn smooth_reversals_do_not_turn_a_gyro_spike_into_a_carve() {
    for hz in [24, 30, 60, 120] {
        let mut raw = vec![0.; hz * 8];
        raw[hz * 4] = 1.;
        let path = smooth_heading(&raw, &raw, hz as f32);
        assert!(path.iter().all(|x| x.abs() < 0.03));
        let turn: Vec<_> = (0..hz * 8)
            .map(|i| {
                let t = (i as f32 / hz as f32 - 4.).abs();
                -0.45 * (1. + t * t).sqrt()
            })
            .collect();
        let path = smooth_heading(&turn, &turn, hz as f32);
        let apex = path
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert!((apex as f32 / hz as f32 - 4.54).abs() < 0.1);
        assert!(
            path.windows(2)
                .all(|w| (w[1] - w[0]).abs() * (hz as f32) < 0.65)
        );
    }
}

#[test]
fn smooth_rejects_brief_head_motion() {
    let mut heading = vec![0.; 300];
    heading[145..155].fill(0.5);
    let path = smooth_heading(&heading, &heading, 30.);
    assert!(path.iter().all(|x| (0.0..0.08).contains(x)));
}

#[test]
fn smooth_stays_symmetric_through_a_pause_in_a_pan() {
    // The two directions must follow mirrored paths even on short clips
    // where the 400 ms sweep window extends past a boundary.
    for hz in [24., 30., 60., 120.] {
        for n in [2, 11, 50, 241] {
            let raw: Vec<_> = (0..n)
                .map(|i| {
                    let t = (i as f32 - (n / 2) as f32) / hz;
                    0.35 * (t - (5. * t).sin() / 5.)
                })
                .collect();
            let reverse: Vec<_> = raw.iter().map(|x| -x).collect();
            let a = smooth_heading(&raw, &raw, hz);
            let b = smooth_heading(&reverse, &reverse, hz);
            for (&left, &right) in a.iter().zip(&b) {
                assert!((left + right).abs() < 1e-6);
                assert!((raw[0]..=raw[n - 1]).contains(&left));
            }
        }
    }
}

#[test]
fn smooth_carves_keep_the_same_phase_at_different_rates() {
    let turn = |hz: usize| {
        let raw: Vec<_> = (0..=hz * 10)
            .map(|i| {
                let t = i as f32 / hz as f32;
                3. + 0.2 * t + 0.22 * (t * 2.).sin()
            })
            .collect();
        smooth_heading(&raw, &raw, hz as f32)
    };
    let a = turn(30);
    let b = turn(60);
    for (i, yaw) in a.iter().enumerate() {
        assert!((yaw - b[2 * i]).abs() < 0.0001);
    }
    let raw: Vec<_> = (0..300).map(|i| i as f32 / 150.).collect();
    let y = smooth_heading(&raw, &raw, 30.);
    assert!((y[150] - (1. - 0.2 * 0.54)).abs() < 0.0001);
}

#[test]
fn gyro_bank_uses_the_selected_heading_and_cancels_counter_pan() {
    let mut rig = Rig::single(2.);
    rig.smooth = (0..=60).map(|i| (i as f32).to_radians()).collect();
    let mut e = crate::edit::Edit::new(61);
    e.level = 3;
    assert_eq!(e.framed(&rig, 30), e.at(30));
    e.bank = 100.;
    assert!(e.framed(&rig, 30)[2] > 23.);
    e.level = 2;
    assert_eq!(e.framed(&rig, 30), e.at(30));
    e.level = 3;
    e.easing = 1;
    e.keys = vec![(0, e.camera), (60, [-60., 0., 0., 100.])];
    assert!(e.framed(&rig, 30)[2].abs() < 0.001);
}
