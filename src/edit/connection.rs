//! A camera key owns the move to the next key in source time. The shot
//! default stays separate, so a global edit preserves deliberate exceptions.
use super::Edit;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Connections = BTreeMap<usize, Curve>;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    Inherit,
    Smooth,
    Linear,
    EaseIn,
    EaseOut,
    Hold,
    Jump,
    FastBoth,
    Glide,
    Custom([f32; 4]),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub frame: usize,
    pub curve: Curve,
}
#[derive(Clone, Copy, Serialize)]
pub struct Move {
    pub frame: usize,
    pub end: usize,
    pub curve: Curve,
    pub inherited: bool,
    pub progress: f32,
}

fn cubic(a: f32, b: f32, t: f32) -> f32 {
    let u = 1. - t;
    t * (3. * u * (u * a + t * b) + t * t)
}
fn parameter(a: f32, b: f32, x: f32) -> f32 {
    // A monotonic cubic can have zero slope at the ends. Bisection
    // also handles coincident controls without unstable divisions.
    if x == 0. || x == 1. {
        return x;
    }
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..21 {
        let t = (lo + hi) * 0.5;
        if cubic(a, b, t) < x {
            lo = t;
        } else {
            hi = t;
        }
    }
    (lo + hi) * 0.5
}
impl Curve {
    pub const PRESETS: [Self; 8] = [
        Self::Inherit,
        Self::Smooth,
        Self::Linear,
        Self::EaseIn,
        Self::EaseOut,
        Self::Hold,
        Self::FastBoth,
        Self::Glide,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Inherit => "Default",
            Self::Smooth => "Smooth",
            Self::Linear => "Linear",
            Self::EaseIn => "Ease in",
            Self::EaseOut => "Ease out",
            Self::Hold => "Hold",
            Self::Jump => "Jump",
            Self::FastBoth => "Fast ends",
            Self::Glide => "Glide",
            Self::Custom(_) => "Custom",
        }
    }
    pub fn handles(self) -> [f32; 4] {
        let a = 1. / 3.;
        let b = 2. / 3.;
        match self {
            Self::Smooth => [a, 0., b, 1.],
            Self::EaseIn => [a, 0., b, a],
            Self::EaseOut => [a, b, b, 1.],
            Self::FastBoth => [a, 0.8, b, 0.2],
            Self::Glide => [0.14, 0., 0.86, 1.],
            Self::Custom(p) => p,
            _ => [a, a, b, b],
        }
    }
    pub(super) fn valid(self) -> bool {
        match self {
            Self::Custom(p) => p.iter().all(|v| (0.0..=1.).contains(v)) && p[0] <= p[2],
            Self::Inherit => false,
            _ => true,
        }
    }
    pub fn sample(self, t: f32) -> f32 {
        if t <= 0. {
            return 0.;
        }
        if t >= 1. {
            return 1.;
        }
        match self {
            Self::Smooth => t * t * (3. - 2. * t),
            Self::EaseIn => t * t,
            Self::EaseOut => t * (2. - t),
            Self::Hold => 0.,
            Self::Jump => 1.,
            Self::FastBoth => cubic(0.8, 0.2, t),
            Self::Custom(_) | Self::Glide => {
                let [x, y, u, v] = self.handles();
                cubic(y, v, parameter(x, u, t))
            }
            _ => t,
        }
    }
}

pub(super) fn check(keys: &[(usize, [f32; 4])], curves: &Connections) -> Result<()> {
    for (&f, &curve) in curves {
        ensure!(
            curve.valid()
                && keys
                    .binary_search_by_key(&f, |k| k.0)
                    .is_ok_and(|i| i + 1 < keys.len()),
            "Invalid connection at frame {f}. Choose a key with a following key and ordered controls in 0–1"
        );
    }
    Ok(())
}

impl Edit {
    pub fn default_curve(&self) -> Curve {
        match self.easing {
            1 => Curve::Linear,
            2 => Curve::EaseIn,
            3 => Curve::EaseOut,
            4 => Curve::Hold,
            _ => Curve::Smooth,
        }
    }
    pub fn curve_from(&self, frame: usize) -> Curve {
        self.connections
            .get(&frame)
            .copied()
            .unwrap_or_else(|| self.default_curve())
    }
    pub fn connection(&self, f: usize) -> Option<Move> {
        let i = self.keys.partition_point(|k| k.0 <= f).checked_sub(1)?;
        let frame = self.keys[i].0;
        let end = self.keys.get(i + 1)?.0;
        let curve = self.curve_from(frame);
        Some(Move {
            frame,
            end,
            curve,
            inherited: !self.connections.contains_key(&frame),
            progress: curve.sample((f - frame) as f32 / (end - frame) as f32),
        })
    }
    pub fn connect(&mut self, frame: usize, curve: Curve) -> Result<()> {
        ensure!(
            self.connection(frame).is_some_and(|m| m.frame == frame),
            "Choose a starting key with a following key"
        );
        if curve == Curve::Inherit {
            self.connections.remove(&frame);
        } else {
            ensure!(
                curve.valid(),
                "Curve handles must lie inside the graph, ordered by time"
            );
            self.connections.insert(frame, curve);
        }
        Ok(())
    }
    pub fn clear_keys(&mut self) {
        self.keys.clear();
        self.connections.clear();
    }
    // Shutter and gyro banking must never treat a held jump as a fast pan.
    pub(crate) fn crosses_hold(&self, lo: usize, hi: usize) -> bool {
        let first = self.keys.partition_point(|k| k.0 <= lo).saturating_sub(1);
        let end = self
            .keys
            .partition_point(|k| k.0 < hi)
            .min(self.keys.len().saturating_sub(1));
        (first..end).any(|i| match self.curve_from(self.keys[i].0) {
            Curve::Hold => self.keys[i + 1].0 <= hi,
            Curve::Jump => self.keys[i].0 >= lo,
            _ => false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path() -> Edit {
        let mut e = Edit::new(121);
        for (f, yaw) in [(0, 170.), (40, -170.), (80, 10.), (120, 30.)] {
            e.set_camera(f, [yaw, 0., 0., 100.], true);
        }
        e
    }
    #[test]
    fn curves_are_monotone_and_hit_keys_even_with_flat_tangents() {
        for curve in Curve::PRESETS.into_iter().skip(1).chain([
            Curve::Custom([0., 1., 0., 0.]),
            Curve::Custom([1., 1., 1., 0.]),
            Curve::Custom([0.4, 0.9, 0.5, 0.1]),
        ]) {
            assert_eq!(curve.sample(0.), 0.);
            assert_eq!(curve.sample(1.), 1.);
            let mut last = 0.;
            for i in 0..=1024 {
                let now = curve.sample(i as f32 / 1024.);
                assert!((0.0..=1.).contains(&now) && now + 1e-6 >= last);
                last = now;
            }
        }
        assert!((Curve::Custom([0.6, 0., 0.82, 1.]).sample(0.5) - 0.275817).abs() < 1e-4);
        assert!(Curve::FastBoth.sample(0.25) > 0.25 && Curve::Glide.sample(0.25) < 0.25);
    }
    #[test]
    fn outgoing_curve_follows_moved_keys_and_cleans_up_on_delete() {
        let mut e = path();
        e.connect(0, Curve::Linear).unwrap();
        e.connect(40, Curve::Hold).unwrap();
        e.connect(80, Curve::Glide).unwrap();
        assert_eq!(e.at(20)[0], -180.);
        assert_eq!(e.at(79)[0], -170.);
        assert_eq!(e.at(80)[0], 10.);
        assert!(e.crosses_hold(79, 80));
        assert!(!e.crosses_hold(80, 81));
        e.retime(1, 48, 121);
        assert_eq!(e.connection(40).unwrap().curve, Curve::Linear);
        assert_eq!(e.connection(48).unwrap().curve, Curve::Hold);
        e.set_camera(60, e.at(60), true);
        assert_eq!(e.curve_from(60), Curve::Hold);
        e.toggle_key(60);
        e.toggle_key(120);
        assert_eq!(e.connections.len(), 2);
        e.connect(48, Curve::Inherit).unwrap();
        assert_eq!(e.connection(48).unwrap().curve, Curve::Smooth);
        e.clear_keys();
        e.validate(121).unwrap();
        assert!(
            serde_json::to_value(e)
                .unwrap()
                .get("connections")
                .is_none()
        );
    }
    #[test]
    fn reject_missing_endpoints_crossed_controls_and_nonfinite_handles() {
        let mut e = path();
        for c in [
            Curve::Custom([0.6, 0., 0.2, 0.4]),
            Curve::Custom([0.3, 0., 0.4, f32::NAN]),
        ] {
            assert!(e.connect(40, c).is_err());
        }
        assert!(e.connect(120, Curve::Linear).is_err());
        assert!(e.connect(10, Curve::Linear).is_err());
        assert!(e.connections.is_empty());
        e.connections.insert(120, Curve::Linear);
        assert!(e.validate(121).is_err());
    }
    #[test]
    fn gyro_and_shutter_ignore_held_jumps_but_preserve_adjacent_moves() {
        use crate::{
            djmd::Rig,
            flow::Flow,
            video::{Frame, Render},
        };
        let mut e = path();
        e.blur = 2;
        e.bank = 70.;
        e.connect(40, Curve::Hold).unwrap();
        e.keys[3].1[0] = 10.;
        let rig = Rig::single(2.);
        let frame = Frame {
            id: 0,
            p010: false,
            data: vec![],
            right: vec![],
            side: 1,
            deep: false,
        };
        let motion = |f| {
            Render {
                frame: &frame,
                rig: &rig,
                f,
                e: &e,
                lut: None,
                dims: (2, 2),
                flow: &Flow::default(),
            }
            .motion(1.)
        };
        assert_eq!(e.framed(&rig, 80)[2], 0.);
        assert!(motion(79).is_none() && motion(80).is_none());
        assert!(motion(20).is_some());
    }
}
