//! Sequence camera transitions use the output clock. Neither member of the
//! overlap needs extra source handles, even on repeated slow motion frames.
use super::{Join, Kind, Timeline};
use crate::effects::Kind as Fx;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct CameraTransition {
    pub kind: Kind,
    pub incoming: bool,
    pub phase: f32,
}

impl Kind {
    fn motion(self) -> Option<(Fx, Fx)> {
        // The incoming camera starts on the opposite side and eases home.
        Some(match self {
            Self::WhipLeft => (Fx::WhipLeft, Fx::WhipRight),
            Self::WhipRight => (Fx::WhipRight, Fx::WhipLeft),
            Self::SpinLeft => (Fx::RollLeft, Fx::RollRight),
            Self::SpinRight => (Fx::RollRight, Fx::RollLeft),
            Self::ZoomIn => (Fx::PunchIn, Fx::PullWide),
            Self::ZoomOut => (Fx::PullWide, Fx::PunchIn),
            Self::Planet => (Fx::TinyPlanet, Fx::TinyPlanet),
            Self::Tunnel => (Fx::SkyTunnel, Fx::SkyTunnel),
            _ => return None,
        })
    }
    pub fn camera(self) -> bool {
        self.motion().is_some()
    }
}
fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

impl Join {
    fn phase(self, local: usize) -> f32 {
        (local as f32 + 1.) / (self.frames as f32 + 1.)
    }
    pub(crate) fn mix(self, local: usize) -> f32 {
        let t = self.phase(local);
        // Concentrate the dissolve in the fastest part of the move. The
        // outer thirds need only one projection, grade and GPU readback.
        if matches!(self.kind, Kind::ZoomIn | Kind::ZoomOut) {
            // Minimize double edges while the fields of view differ.
            smooth(5. * t - 2.)
        } else if self.kind.camera() {
            smooth(3. * t - 1.)
        } else {
            t
        }
    }
}

impl CameraTransition {
    pub(crate) fn effect(self) -> Option<(Fx, f32)> {
        let (a, b) = self.kind.motion()?;
        let t = if self.incoming {
            1. - self.phase
        } else {
            self.phase
        };
        let w = match a {
            // A whole revolution keeps the two cameras at the same relative
            // orientation and speed throughout the dissolve, modulo 360°.
            Fx::RollLeft | Fx::RollRight | Fx::WhipLeft | Fx::WhipRight => {
                smooth(t) * (360. / a.angle())
            }
            Fx::TinyPlanet | Fx::SkyTunnel => smooth(t * 2.25),
            _ => smooth(t * 1.5),
        };
        Some((if self.incoming { b } else { a }, w))
    }
}

impl Timeline {
    pub fn camera_transition(&self, index: usize, local: usize) -> Option<CameraTransition> {
        let clip = self.clips.get(index)?;
        if let Some(prev) = index.checked_sub(1).map(|p| self.clips[p].join)
            && local < prev.frames
        {
            return prev.kind.camera().then(|| CameraTransition {
                kind: prev.kind,
                incoming: true,
                phase: prev.phase(local),
            });
        }
        let join = clip.join;
        if !join.kind.camera() {
            return None;
        }
        let offset = local.checked_sub(clip.len_at(self.fps).checked_sub(join.frames)?)?;
        (offset < join.frames).then(|| CameraTransition {
            kind: join.kind,
            incoming: false,
            phase: join.phase(offset),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        edit::Edit,
        effects::{Effect, Shape},
        sequence::Segment,
    };
    fn pair(kind: Kind) -> Timeline {
        let mut part = Segment {
            source: "test.OSV".into(),
            frames: 20,
            fps: 30.,
            speed: 0.25,
            curve: vec![],
            start: 0,
            end: 20,
            edit: Edit::new(20).into(),
            has_audio: true,
            volume: 100.,
            join: Join::default(),
        };
        let b = part.clone();
        part.join = Join { kind, frames: 17 };
        Timeline {
            clips: vec![part, b],
            ..Default::default()
        }
    }
    #[test]
    fn overlap_runs_on_output_clock_and_releases_both_cameras() {
        let mut doc = pair(Kind::WhipRight);
        doc.validate().unwrap();
        let mut e = Edit::new(20);
        e.camera = [0., -18., 0., 103.];
        let start = doc.spans()[1].start;
        assert_eq!(start, 63);
        assert!(doc.camera_transition(0, start - 1).is_none());
        assert!(doc.camera_transition(1, 17).is_none());
        assert!(!doc.repeated_sample(start, start + 1));
        assert_eq!(
            doc.clips[1].source_frame(0, 30.),
            doc.clips[1].source_frame(1, 30.)
        );
        let mut last = [0.; 2];
        for i in 0..17 {
            let a = doc.camera_transition(0, start + i).unwrap();
            let b = doc.camera_transition(1, i).unwrap();
            assert!(!a.incoming && b.incoming && a.phase == b.phase);
            for (k, t) in [a, b].into_iter().enumerate() {
                e.transition = Some(t);
                let yaw = e.effected(0, e.camera)[0];
                let delta = crate::edit::wrap(yaw - last[k]);
                assert!(delta > 0. && delta < 31.);
                last[k] = yaw;
            }
            assert!(crate::edit::wrap(last[0] - last[1]).abs() < 0.001);
        }
        assert!(last[0].abs() < 4.);
        let encoded = serde_json::to_value(&e).unwrap();
        assert!(encoded.get("transition").is_none());
        e.transition = doc.camera_transition(1, 17);
        assert_eq!(e.effected(5, e.camera), e.camera);
        doc.output.format = 3;
        assert!(doc.validate().is_err());
        doc.clips[0].join.kind = Kind::Dissolve;
        doc.validate().unwrap();
    }
    #[test]
    fn only_middle_of_camera_move_requires_both_images() {
        for kind in Kind::GRID.into_iter().flatten().filter(|k| k.camera()) {
            let join = Join { kind, frames: 17 };
            let values: Vec<_> = (0..17).map(|i| join.mix(i)).collect();
            assert_eq!(values[5], 0.);
            assert_eq!(values[8], 0.5);
            assert_eq!(values[11], 1.);
            assert!(values.windows(2).all(|w| w[1] >= w[0]));
            assert_eq!((Join { kind, frames: 1 }).mix(0), 0.5);
        }
        assert_eq!(
            (Join {
                kind: Kind::Dissolve,
                frames: 3
            })
            .mix(0),
            0.25
        );
    }
    #[test]
    fn globe_joins_preserve_underlying_roll_and_fit_each_output() {
        let mut e = Edit::new(20);
        e.effects.push(Effect {
            kind: Fx::RollRight,
            start: 0,
            end: 20,
            shape: Shape::Hold,
            strength: 50.,
        });
        for format in [0, 1, 2] {
            e.format = format;
            for (kind, pitch) in [(Kind::Planet, -90.), (Kind::Tunnel, 90.)] {
                let doc = pair(kind);
                e.transition = doc.camera_transition(1, 8);
                let cam = e.effected(2, [0., -25., 0., 130.]);
                assert_eq!((cam[1], cam[2]), (pitch, 45.));
                let (w, h) = e.dimensions(false);
                assert!((w as f32 / e.lens(2).radius(cam[3]) - 0.5 * w.min(h) as f32).abs() < 0.01);
            }
        }
    }
}
