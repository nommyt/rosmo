//! Camera effects are evaluated after tracking and gyro banking. Their
//! source clock is independent of trim, timeline fps and playback speed.
use crate::edit::{Edit, Lens, wrap};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    TinyPlanet,
    SkyTunnel,
    PlanetTwist,
    TunnelTwist,
    PunchIn,
    PullWide,
    RollLeft,
    RollRight,
    WhipLeft,
    WhipRight,
}

impl Kind {
    pub const GRID: [[(&'static str, Self); 2]; 5] = [
        [
            ("Tiny planet", Self::TinyPlanet),
            ("Sky tunnel", Self::SkyTunnel),
        ],
        [
            ("Planet twist", Self::PlanetTwist),
            ("Tunnel twist", Self::TunnelTwist),
        ],
        [("Punch in", Self::PunchIn), ("Pull wide", Self::PullWide)],
        [
            ("Roll left", Self::RollLeft),
            ("Roll right", Self::RollRight),
        ],
        [
            ("Whip left", Self::WhipLeft),
            ("Whip right", Self::WhipRight),
        ],
    ];
    pub fn name(self) -> &'static str {
        Self::GRID
            .into_iter()
            .flatten()
            .find(|p| p.1 == self)
            .unwrap()
            .0
    }
}
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    #[default]
    Pulse,
    Enter,
    Exit,
    Hold,
}
impl Shape {
    pub const ALL: [Self; 4] = [Self::Pulse, Self::Enter, Self::Exit, Self::Hold];
    fn weight(self, t: f32) -> f32 {
        // Leave a short plateau around the midpoint for a readable reveal.
        let v = match self {
            Self::Pulse => (t.min(1. - t) * 2.5).min(1.),
            Self::Enter => t,
            Self::Exit => 1. - t,
            Self::Hold => return 1.,
        };
        v * v * (3. - 2. * v)
    }
}

fn full() -> f32 {
    100.
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    #[serde(default)]
    pub shape: Shape,
    #[serde(default = "full")]
    pub strength: f32,
}

impl Effect {
    pub fn contains(&self, f: usize) -> bool {
        (self.start..self.end).contains(&f)
    }
    fn check(&self, frames: usize) -> Result<()> {
        ensure!(
            self.end <= frames && self.end.saturating_sub(self.start) >= 3,
            "Use at least three source frames inside the recording"
        );
        ensure!(
            (0.0..=100.).contains(&self.strength),
            "Effect strength must be 0–100%"
        );
        Ok(())
    }
    fn amount(self, f: usize) -> f32 {
        let t = (f - self.start) as f32 / (self.end - self.start - 1) as f32;
        self.shape.weight(t) * self.strength / 100.
    }
}
impl Kind {
    pub(crate) fn angle(self) -> f32 {
        match self {
            Self::RollLeft | Self::RollRight => 90.,
            Self::WhipLeft | Self::WhipRight => 135.,
            _ => 0.,
        }
    }
    fn apply(self, format: u8, mut cam: [f32; 4], w: f32) -> [f32; 4] {
        match self {
            Kind::PunchIn => cam[3] = (cam[3] * (1. - 0.55 * w)).max(1.),
            Kind::PullWide => cam[3] += (176. - cam[3]).max(0.) * w,
            Kind::RollLeft => cam[2] -= self.angle() * w,
            Kind::RollRight => cam[2] += self.angle() * w,
            Kind::WhipLeft => cam[0] = wrap(cam[0] - self.angle() * w),
            Kind::WhipRight => cam[0] = wrap(cam[0] + self.angle() * w),
            kind => {
                let sky = matches!(kind, Kind::SkyTunnel | Kind::TunnelTwist);
                cam[1] += ((if sky { 90. } else { -90. }) - cam[1]) * w;
                if matches!(kind, Kind::PlanetTwist | Kind::TunnelTwist) {
                    cam[2] += 180. * w;
                }
                // At full strength the horizon has a radius of one
                // stereographic unit. Fit it to half the shorter side.
                let target = if format == 0 {
                    4. * (32f32 / 9.).atan()
                } else {
                    4. * 2f32.atan()
                };
                cam[3] += (target.to_degrees() - cam[3]) * w;
            }
        }
        cam
    }
    fn globe(self) -> bool {
        matches!(
            self,
            Kind::TinyPlanet | Kind::SkyTunnel | Kind::PlanetTwist | Kind::TunnelTwist
        )
    }
}

impl Edit {
    /// Show the peak on a disposable render copy, leaving the edit and history alone.
    pub fn audition(&mut self, kind: Kind, frame: usize, frames: usize) {
        let strength = self.effect_at(frame).map_or(100., |fx| fx.strength);
        self.effects.clear();
        self.effects.push(Effect {
            kind,
            start: 0,
            end: frames,
            shape: Shape::Hold,
            strength,
        });
    }

    pub(crate) fn check_effects(&self, frames: usize) -> Result<()> {
        ensure!(
            self.effects.len() <= 256,
            "Use at most 256 camera effects per clip"
        );
        let mut limit = 0;
        for fx in &self.effects {
            fx.check(frames)?;
            ensure!(
                fx.start >= limit,
                "Camera effects must be sorted and cannot overlap"
            );
            limit = fx.end;
        }
        Ok(())
    }
    /// Replace by original start, even after a trim obscures that endpoint.
    pub fn change_effect(
        &mut self,
        frames: usize,
        replace: Option<usize>,
        effect: Option<Effect>,
    ) -> Result<()> {
        let mut effects = self.effects.clone();
        if let Some(first) = replace {
            let pos = effects
                .binary_search_by_key(&first, |e| e.start)
                .map_err(|_| anyhow::anyhow!("No camera effect starts at {first}"))?;
            effects.remove(pos);
        }
        if let Some(fx) = effect {
            effects.insert(effects.partition_point(|e| e.start < fx.start), fx);
        } else {
            ensure!(replace.is_some(), "Choose an effect to add or remove");
        }
        let old = std::mem::replace(&mut self.effects, effects);
        if let Err(err) = self.check_effects(frames) {
            self.effects = old;
            return Err(err);
        }
        Ok(())
    }
    pub fn effect_at(&self, f: usize) -> Option<Effect> {
        self.effects
            .get(self.effects.partition_point(|e| e.end <= f))
            .copied()
            .filter(|fx| fx.contains(f))
    }
    /// Apply the effect to a banked camera. Keep the unmodified camera
    /// available for keyframe edits, track baking and reusable views.
    pub fn effected(&self, f: usize, mut cam: [f32; 4]) -> [f32; 4] {
        for (kind, w) in self.layers(f) {
            cam = kind.apply(self.format, cam, w);
        }
        cam
    }
    fn layers(&self, f: usize) -> impl Iterator<Item = (Kind, f32)> {
        let source = self.effect_at(f).map(|fx| (fx.kind, fx.amount(f)));
        let overlap = self.transition.and_then(|t| t.effect());
        [source, overlap]
            .into_iter()
            .flatten()
            .filter(move |(_, w)| self.format != 3 && *w > 0.)
    }
    pub(crate) fn lens(&self, f: usize) -> Lens {
        let mut lens = self.base_lens();
        for (kind, w) in self.layers(f) {
            if kind.globe() {
                // Open the lens ahead of the FOV crossing 180 degrees.
                lens.curvature += (1. - lens.curvature) * w * (2. - w);
                lens.action *= 1. - w;
            }
        }
        lens
    }
    pub fn render_curvature(&self, f: usize) -> f32 {
        self.lens(f).curvature
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        djmd::Rig,
        track::{Track, orientation},
    };
    fn planet() -> Effect {
        Effect {
            kind: Kind::TinyPlanet,
            start: 10,
            end: 111,
            shape: Shape::Pulse,
            strength: 100.,
        }
    }
    #[test]
    fn globe_field_of_view_round_trips_at_every_phase() {
        let mut e = Edit::new(140);
        e.effects.push(planet());
        let rig = Rig::single(2.);
        for format in [0, 1, 2] {
            e.format = format;
            for k in [0., 0.5, 1.] {
                e.curvature = k;
                for fov in [2., 90., 170., 178.9] {
                    e.camera[3] = fov;
                    for f in 10..=60 {
                        let cam = e.framed(&rig, f);
                        let lens = e.lens(f);
                        let r = lens.radius(cam[3]);
                        assert!(r.is_finite() && r > 0.);
                        let edge = lens.ray(r, 0.).normalize();
                        let angle = 2. * edge.x.atan2(edge.y).to_degrees();
                        assert!(
                            (angle - cam[3]).abs() < 0.002,
                            "{k} {fov} {f} {angle} {cam:?}"
                        );
                    }
                }
            }
            let (w, h) = e.dimensions(false);
            let cam = e.framed(&rig, 60);
            let r = e.lens(60).radius(cam[3]);
            assert!((w as f32 / r - 0.5 * w.min(h) as f32).abs() < 0.01);
            assert_eq!(cam[1], -90.);
        }
    }
    #[test]
    fn effects_are_bounded_non_destructive_and_panorama_safe() {
        let mut e = Edit::new(140);
        e.keys = vec![(0, [179., -15., 0., 110.]), (110, [-173., -24., 4., 105.])];
        e.tracking = Some(Track::world(0, vec![[5., 7., 1., 1.]; 140], 30.));
        let rig = Rig::single(2.);
        let base = e.clone();
        for (_, kind) in Kind::GRID.into_iter().flatten() {
            let fx = Effect { kind, ..planet() };
            e.effects = vec![fx];
            e.validate(140).unwrap();
            for f in [9, 10, 110, 111] {
                assert_eq!(e.framed(&rig, f), base.framed(&rig, f));
            }
            assert_ne!(e.framed(&rig, 60), base.framed(&rig, 60));
            assert_eq!(e.at(60), base.at(60));
            e.format = 3;
            assert_eq!(e.framed(&rig, 60), e.at(60));
            assert_eq!(e.render_curvature(60), e.curvature);
            e.format = 0;
            e.effects[0].strength = 0.;
            assert_eq!(e.framed(&rig, 60), base.at(60));
        }
        e.effects.clear();
        assert_eq!(e, base);
    }
    #[test]
    fn planet_overlay_follows_actual_screen_ray() {
        let mut e = Edit::new(140);
        e.effects.push(planet());
        let rig = Rig::single(2.);
        let t = Track::world(0, vec![[23., -21., 1., 1.]; 140], 30.);
        for f in [34, 60, 89] {
            let cam = e.framed(&rig, f);
            let lens = e.lens(f);
            let [l, top, r, b] = t.overlay_at(&e, f, cam).unwrap();
            let radius = lens.radius(cam[3]);
            let dir = orientation(cam)
                * lens.ray((l + r - 1.) * radius, (1. - top - b) * radius * 9. / 16.);
            assert!(
                dir.normalize()
                    .abs_diff_eq(crate::track::direction(23., -21.), 1e-5)
            );
        }
    }
    #[test]
    fn invalid_ranges_never_replace_the_last_good_effect() {
        let mut e = Edit::new(200);
        let fx = planet();
        e.change_effect(200, None, Some(fx)).unwrap();
        for bad in [
            Effect { start: 110, ..fx },
            Effect { end: 201, ..fx },
            Effect {
                strength: f32::NAN,
                ..fx
            },
            Effect {
                strength: 101.,
                ..fx
            },
            Effect { end: 9, ..fx },
        ] {
            assert!(e.change_effect(200, Some(10), Some(bad)).is_err());
            assert_eq!(e.effects, [fx]);
        }
        assert!(e.change_effect(200, None, Some(fx)).is_err());
        assert!(e.change_effect(200, Some(4), None).is_err());
        assert_eq!(e.effects, [fx]);
    }
}
