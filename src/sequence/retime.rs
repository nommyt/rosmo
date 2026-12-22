//! A speed point lives on a source boundary. Between points the rate
//! changes linearly in playback time, so source position is quadratic.
use super::Segment;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Ramp {
    RampUp,
    RampDown,
    Highlight,
    Rush,
    Montage,
    Pulse,
}

impl Ramp {
    pub const GRID: [[(&'static str, Self); 2]; 3] = [
        [("Ramp up", Self::RampUp), ("Ramp down", Self::RampDown)],
        [("Highlight", Self::Highlight), ("Rush", Self::Rush)],
        [("Montage", Self::Montage), ("Pulse", Self::Pulse)],
    ];
    pub fn points(self, start: usize, end: usize) -> Result<Vec<(usize, f64)>> {
        let knots: &[(usize, f64)] = match self {
            Self::RampUp => &[(0, 1.), (20, 1.), (90, 4.), (100, 4.)],
            Self::RampDown => &[(0, 4.), (10, 4.), (80, 1.), (100, 1.)],
            Self::Highlight => &[(0, 3.), (35, 1.), (45, 0.5), (55, 0.5), (65, 1.), (100, 3.)],
            Self::Rush => &[(0, 1.), (15, 1.), (45, 6.), (55, 6.), (85, 1.), (100, 1.)],
            Self::Montage => &[(0, 1.), (22, 3.), (35, 0.5), (60, 1.), (75, 4.), (100, 1.)],
            Self::Pulse => &[(0, 1.), (20, 4.), (40, 1.), (60, 4.), (80, 1.), (100, 1.)],
        };
        let points: Vec<_> = knots
            .iter()
            .map(|&(p, v)| (start + ((end - start) * p + 50) / 100, v))
            .collect();
        ensure!(
            points.windows(2).all(|w| w[0].0 < w[1].0),
            "Extend this shot to fit the speed preset"
        );
        Ok(points)
    }
}

impl Segment {
    pub(super) fn validate_curve(&self) -> Result<()> {
        ensure!(
            self.curve.is_empty()
                || (self.speed == 1.
                    && (2..=32).contains(&self.curve.len())
                    && self
                        .curve
                        .iter()
                        .all(|&(f, v)| f <= self.frames && (0.25..=8.).contains(&v))
                    && self.curve.windows(2).all(|p| p[0].0 < p[1].0)),
            "Use 2–32 increasing source boundaries and speeds between 0.25× and 8×"
        );
        Ok(())
    }
    /// Squared velocity varies linearly with source distance.
    pub fn speed_at(&self, source: f64) -> f64 {
        let i = self.curve.partition_point(|&(f, _)| (f as f64) <= source);
        match (i.checked_sub(1).map(|j| self.curve[j]), self.curve.get(i)) {
            (Some((a, u)), Some(&(b, v))) => {
                let t = (source - a as f64) / (b - a) as f64;
                (u * u + t * (v * v - u * u)).sqrt()
            }
            (Some((_, v)), _) | (_, Some(&(_, v))) => v,
            _ => self.speed,
        }
    }
    // Measure elapsed playback time in units of 1/source_fps, relative to
    // the first knot. Keep the same origin when a shot is split or trimmed.
    pub(crate) fn elapsed(&self, source: f64) -> f64 {
        let Some(&(first, v)) = self.curve.first() else {
            return source / self.speed;
        };
        if source <= first as f64 {
            return (source - first as f64) / v;
        }
        let mut t = 0.;
        for pair in self.curve.windows(2) {
            let [(a, u), (b, v)] = [pair[0], pair[1]];
            if source < b as f64 {
                return t + 2. * (source - a as f64) / (u + self.speed_at(source));
            }
            t += 2. * (b - a) as f64 / (u + v);
        }
        let &(last, v) = self.curve.last().unwrap();
        t + (source - last as f64) / v
    }
    pub(crate) fn source_at(&self, mut t: f64) -> f64 {
        let Some(&(first, v)) = self.curve.first() else {
            return t * self.speed;
        };
        if t <= 0. {
            return first as f64 + t * v;
        }
        for pair in self.curve.windows(2) {
            let [(a, u), (b, v)] = [pair[0], pair[1]];
            let duration = 2. * (b - a) as f64 / (u + v);
            if t < duration {
                return a as f64 + t * (u + 0.5 * (v - u) * t / duration);
            }
            t -= duration;
        }
        let &(last, v) = self.curve.last().unwrap();
        last as f64 + t * v
    }
    pub(super) fn tick(&self, source: usize, rate: f64) -> f64 {
        (self.elapsed(source as f64) * rate / self.fps + 0.5).floor()
    }
    pub fn shift_boundary(&self, source: usize, seconds: f64) -> usize {
        self.source_at(self.elapsed(source as f64) + seconds * self.fps)
            .round()
            .clamp(0., self.frames as f64) as usize
    }
    /// Clip the graph to the visible trim without changing its timing.
    pub fn visible_curve(&self) -> Vec<(usize, f64)> {
        let mut points = vec![(self.start, self.speed_at(self.start as f64))];
        points.extend(
            self.curve
                .iter()
                .copied()
                .filter(|&(f, _)| f > self.start && f < self.end),
        );
        points.push((self.end, self.speed_at(self.end as f64)));
        points
    }
}
