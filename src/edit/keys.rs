//! Manual camera ranges use inclusive source-frame endpoints. The clipboard
//! owns only relative key times and angles. Subject paths stay on their shot.
use super::{Curve, Edit};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyBlock {
    pub fps: f64,
    pub keys: Vec<(usize, [f32; 4])>,
    pub curves: Vec<Curve>,
    pub default: Curve,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum KeyRange {
    Delete {
        first: usize,
        last: usize,
    },
    Reverse {
        first: usize,
        last: usize,
    },
    Move {
        first: usize,
        last: usize,
        to: usize,
        until: Option<usize>,
    },
    Duplicate {
        first: usize,
        last: usize,
        to: usize,
        until: Option<usize>,
    },
    Paste {
        block: KeyBlock,
        to: usize,
        until: Option<usize>,
    },
}

impl Curve {
    fn reversed(self) -> Self {
        match self {
            Self::EaseIn => Self::EaseOut,
            Self::EaseOut => Self::EaseIn,
            Self::Hold => Self::Jump,
            Self::Jump => Self::Hold,
            Self::Custom([a, b, c, d]) => Self::Custom([1. - c, 1. - d, 1. - a, 1. - b]),
            v => v,
        }
    }
}

fn rate(fps: f64) -> Result<()> {
    ensure!(fps.is_finite() && fps > 0., "Invalid source frame rate");
    Ok(())
}

impl KeyBlock {
    pub fn span(&self) -> usize {
        self.keys.last().map_or(0, |k| k.0)
    }

    fn validate(&self) -> Result<()> {
        rate(self.fps)?;
        ensure!(
            self.keys.first().is_some_and(|k| k.0 == 0)
                && self.keys.windows(2).all(|w| w[0].0 < w[1].0)
                && self
                    .keys
                    .iter()
                    .all(|(_, cam)| cam.iter().all(|v| v.is_finite())
                        && (1.0..179.).contains(&cam[3])),
            "Expected ordered camera keys starting at zero"
        );
        ensure!(
            self.default.valid()
                && self.curves.len() == self.keys.len() - 1
                && self
                    .curves
                    .iter()
                    .all(|c| *c == Curve::Inherit || c.valid()),
            "Invalid camera range curves"
        );
        Ok(())
    }

    fn reverse(&mut self) {
        let span = self.span();
        self.keys.reverse();
        for k in &mut self.keys {
            k.0 = span - k.0;
        }
        self.curves.reverse();
        for curve in &mut self.curves {
            let actual = if *curve == Curve::Inherit {
                self.default
            } else {
                *curve
            };
            if actual.reversed() != actual {
                *curve = actual.reversed();
            }
        }
    }

    fn place(&mut self, fps: f64, to: usize, until: Option<usize>) -> Result<usize> {
        self.validate()?;
        rate(fps)?;
        let span = self.span();
        let end = match until {
            Some(frame) => frame,
            None if fps == self.fps => to.checked_add(span).context("Range overflow")?,
            None => to
                .checked_add((span as f64 * fps / self.fps).round() as usize)
                .context("Range overflow")?,
        };
        ensure!(
            end >= to && (end == to) == (span == 0),
            "Choose a positive duration for multiple keys, or one frame for a single key"
        );
        // Round relative times once, keeping both endpoints exact even on
        // mixed-rate material. Never silently collapse two camera keys.
        if span == 0 {
            self.keys[0].0 = to;
        } else {
            for k in &mut self.keys {
                let delta = (k.0 as u128 * (end - to) as u128 + span as u128 / 2) / span as u128;
                k.0 = to + delta as usize;
            }
        }
        ensure!(
            self.keys.windows(2).all(|w| w[0].0 < w[1].0),
            "Two keys land on one frame. Use a longer range"
        );
        Ok(end)
    }
}

impl Edit {
    pub fn copy_keys(
        &self,
        trim: Range<usize>,
        fps: f64,
        first: usize,
        last: usize,
    ) -> Result<KeyBlock> {
        rate(fps)?;
        ensure!(self.format != 3, "Choose a reframed view");
        ensure!(
            first <= last && self.vacant(first, trim).is_some_and(|r| r.contains(&last)),
            "Select keys within one untracked part of the trim"
        );
        let a = self.keys.partition_point(|k| k.0 < first);
        let b = self.keys.partition_point(|k| k.0 <= last);
        let selected = &self.keys[a..b];
        ensure!(
            selected.first().is_some_and(|k| k.0 == first)
                && selected.last().is_some_and(|k| k.0 == last),
            "Both ends of the selection must be camera keys"
        );
        Ok(KeyBlock {
            fps,
            default: self.default_curve(),
            keys: selected.iter().map(|&(f, cam)| (f - first, cam)).collect(),
            curves: selected
                .windows(2)
                .map(|w| {
                    self.connections
                        .get(&w[0].0)
                        .copied()
                        .unwrap_or(Curve::Inherit)
                })
                .collect(),
        })
    }

    pub fn edit_keys(
        &mut self,
        trim: Range<usize>,
        fps: f64,
        action: KeyRange,
    ) -> Result<Option<(usize, usize)>> {
        ensure!(self.format != 3, "Choose a reframed view");
        let mut remove = None;
        let (mut block, to, until) = match action {
            KeyRange::Paste { block, to, until } => (block, to, until),
            KeyRange::Delete { first, last } => {
                self.copy_keys(trim, fps, first, last)?;
                self.erase_keys(first, last);
                return Ok(None);
            }
            KeyRange::Reverse { first, last } => {
                ensure!(first < last, "Select two or more keys to reverse");
                let mut block = self.copy_keys(trim.clone(), fps, first, last)?;
                block.reverse();
                remove = Some((first, last));
                (block, first, Some(last))
            }
            KeyRange::Duplicate {
                first,
                last,
                to,
                until,
            } => (self.copy_keys(trim.clone(), fps, first, last)?, to, until),
            KeyRange::Move {
                first,
                last,
                to,
                until,
            } => {
                let block = self.copy_keys(trim.clone(), fps, first, last)?;
                remove = Some((first, last));
                (block, to, until)
            }
        };
        let end = block.place(fps, to, until)?;
        let gap = self
            .vacant(to, trim)
            .context("Destination outside the trim or inside a track")?;
        ensure!(
            gap.contains(&end),
            "Range crosses tracking or the end of the trim"
        );
        let (lo, hi) = if let Some((first, last)) = remove {
            ensure!(gap.contains(&first), "Cannot move across a subject track");
            (to.min(first), end.max(last))
        } else {
            (to, end)
        };
        let i = self.keys.partition_point(|k| k.0 < lo);
        let j = self.keys.partition_point(|k| k.0 <= hi);
        ensure!(
            self.keys[i..j]
                .iter()
                .all(|k| remove.is_some_and(|(a, b)| (a..=b).contains(&k.0))),
            "Existing camera keys in the way. Choose a free interval"
        );
        // All checks precede mutation. Carry the outgoing boundary curve
        // when moving a range, but never paste a curve to an unrelated key.
        if let Some((first, last)) = remove {
            let tail = self.connections.get(&last).copied();
            self.connections.retain(|&f, _| f < first || f > last);
            if let Some(c) = tail {
                self.connections.insert(end, c);
            }
        }
        for (&(frame, _), curve) in block.keys.iter().zip(block.curves) {
            if curve != Curve::Inherit {
                self.connections.insert(frame, curve);
            } else if block.default != self.default_curve() {
                self.connections.insert(frame, block.default);
            }
        }
        self.keys.splice(i..j, block.keys);
        Ok(Some((to, end)))
    }

    fn erase_keys(&mut self, first: usize, last: usize) {
        self.camera = self.manual(first);
        self.keys.retain(|k| k.0 < first || k.0 > last);
        let tail = self.keys.last().map(|k| k.0);
        self.connections
            .retain(|&f, _| (f < first || f > last) && Some(f) != tail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path() -> Edit {
        let mut e = Edit::new(300);
        e.keys = vec![
            (10, [172., 5., 0., 115.]),
            (40, [-170., -10., 6., 125.]),
            (90, [10., 33., -5., 112.]),
            (100, [55., 4., 2., 89.]),
        ];
        e
    }
    #[test]
    fn reversing_preserves_the_rendered_arc_and_hold_timing() -> Result<()> {
        for curve in Curve::PRESETS
            .into_iter()
            .chain([Curve::Jump, Curve::Custom([0.14, 0.35, 0.9, 0.74])])
        {
            let mut e = path();
            e.connect(10, curve)?;
            e.connect(40, curve)?;
            e.connect(90, Curve::Glide)?;
            let before = e.clone();
            e.edit_keys(
                0..300,
                30.,
                KeyRange::Reverse {
                    first: 10,
                    last: 90,
                },
            )?;
            assert_eq!(e.keys[1].0, 60);
            assert_eq!(e.curve_from(90), Curve::Glide);
            for frame in 10..=90 {
                for (a, b) in e.at(frame).into_iter().zip(before.at(100 - frame)) {
                    assert!((a - b).abs() < 0.001, "{curve:?} at {frame} {a} vs {b}");
                }
            }
            if curve == Curve::Hold {
                assert!(e.crosses_hold(10, 11) && e.crosses_hold(60, 61));
                assert!(!e.crosses_hold(11, 60));
            }
            e.validate(300)?;
        }
        Ok(())
    }
    #[test]
    fn round_trip_copy_keeps_inherited_easing_across_different_rates() -> Result<()> {
        let mut src = path();
        src.easing = 2;
        src.connect(40, Curve::Glide)?;
        let block = src.copy_keys(10..100, 30., 10, 90)?;
        let mut e = Edit::new(300);
        let block = serde_json::from_slice(&serde_json::to_vec(&block)?)?;
        let r = e.edit_keys(
            0..300,
            60.,
            KeyRange::Paste {
                block,
                to: 20,
                until: None,
            },
        )?;
        assert_eq!(r, Some((20, 180)));
        for f in 10..=90 {
            assert_eq!(e.at(f * 2), src.at(f));
        }
        assert_eq!(e.curve_from(20), Curve::EaseIn);
        assert_eq!(e.curve_from(80), Curve::Glide);
        e.validate(300)
    }
    #[test]
    fn move_is_atomic_at_tracks_collisions_and_trim_edges() -> Result<()> {
        let mut e = path();
        e.connect(90, Curve::EaseOut)?;
        e.tracking = Some(crate::track::Track::world(
            120,
            vec![[0., 0., 1., 1.]; 20],
            30.,
        ));
        for (to, until) in [
            (9, None),
            (20, None),
            (40, Some(41)),
            (110, Some(158)),
            (145, None),
            (usize::MAX, None),
        ] {
            let original = e.clone();
            assert!(
                e.edit_keys(
                    10..250,
                    30.,
                    KeyRange::Move {
                        first: 10,
                        last: 90,
                        to,
                        until
                    }
                )
                .is_err()
            );
            assert_eq!(e, original);
        }
        e.edit_keys(
            0..300,
            30.,
            KeyRange::Move {
                first: 10,
                last: 90,
                to: 20,
                until: Some(60),
            },
        )?;
        assert_eq!(e.keys[1].0, 35);
        assert_eq!(e.curve_from(60), Curve::EaseOut);
        e.edit_keys(
            0..300,
            30.,
            KeyRange::Delete {
                first: 100,
                last: 100,
            },
        )?;
        assert!(e.connections.is_empty());
        e.validate(300)
    }
    #[test]
    fn clipboard_rejects_malformed_or_overlapping_timings() -> Result<()> {
        let mut e = path();
        let block = e.copy_keys(0..300, 30., 10, 90)?;
        for i in 0..5 {
            let mut b = block.clone();
            match i {
                0 => b.fps = 0.,
                1 => b.keys[0].0 = 2,
                2 => b.keys[0].1[3] = 300.,
                3 => b.curves.clear(),
                _ => b.keys[1].0 = 0,
            }
            assert!(
                e.edit_keys(
                    0..300,
                    30.,
                    KeyRange::Paste {
                        block: b,
                        to: 110,
                        until: None
                    }
                )
                .is_err()
            );
            assert_eq!(e, path());
        }
        e.edit_keys(
            0..300,
            30.,
            KeyRange::Duplicate {
                first: 10,
                last: 10,
                to: 110,
                until: None,
            },
        )?;
        assert_eq!(e.at(110), e.at(10));
        e.validate(300)
    }
}
