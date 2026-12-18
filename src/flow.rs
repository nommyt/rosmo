//! Local optical flow along the circular seam. The lenses lie on the Y axis,
//! so epipolar lines become rows in this XZ-ring parameterization. Estimate
//! the displacement at the midpoint, rather than privileging either lens.
use crate::{djmd::Rig, video::Frame};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::f32::consts::TAU;

const STEP: f32 = 0.002;
const N: usize = 1024;
const HALF: usize = 32;
const W: usize = 2 * HALF + 1;
const ZERO: usize = 22;
const D: usize = 37;
const SEARCH: usize = 7;
type Row = [[f32; W]; 2];

// The overlap ring depends only on lens calibration. Store normalized
// coordinates once so the same map serves proxy, monitor and original frames.
type Coordinates = [[Vec2; W]; 2];
pub(crate) type Strip = Vec<Coordinates>;
fn coordinates(rig: &Rig, i: usize) -> Coordinates {
    let (s, c) = (i as f32 * TAU / N as f32).sin_cos();
    std::array::from_fn(|j| {
        let lens = &rig.lenses[j];
        let base = lens.rotation * Vec3::new(c, 0., s);
        let tangent = lens.rotation * Vec3::Y;
        std::array::from_fn(|x| {
            let b = (x as f32 - HALF as f32) * STEP;
            lens.project((base + b * tangent).normalize()).0
        })
    })
}
fn row<const DEEP: bool>(frame: &Frame, points: &Coordinates) -> Row {
    std::array::from_fn(|j| std::array::from_fn(|x| frame.luma::<DEEP>(points[j][x], j)))
}
type Costs = [f32; D];
// Each row contributes to five overlapping supports. Evaluate its patch
// errors once, then gather the five partial sums around the seam.
fn partial([a, b]: &Row) -> (Costs, Costs) {
    let mut errors = [0.; D];
    let mut texture = [0.; D];
    for (k, score) in errors.iter_mut().enumerate() {
        for x in HALF - 6..=HALF + 6 {
            let (u, v) = (x + ZERO - k, x + k - ZERO);
            let da = a[u + 1] - a[u - 1];
            let db = b[v + 1] - b[v - 1];
            texture[k] += da.abs().min(db.abs()).min(0.1);
            *score += (a[u] - b[v]).abs().min(0.16) + 0.35 * (da - db).abs().min(0.12);
        }
    }
    (errors, texture)
}
fn matching_costs(rows: &[(Costs, Costs)], i: usize) -> Costs {
    let mut errors = [0f32; D];
    let mut texture = [0f32; D];
    for j in 0..5 {
        let (e, t) = &rows[(i + N + j - 2) % N];
        for k in 0..D {
            errors[k] += e[k];
            texture[k] += t[k];
        }
    }
    for (k, score) in errors.iter_mut().enumerate() {
        let d = k.abs_diff(ZERO) as f32;
        *score = score.min(5.) + 0.012 * d + 0.004 * d * d / (1. + texture[k] * 3.);
    }
    errors
}

// Aggregate costs in both directions around the ring. Use a warm-up lap
// across the wrap point. A hard slope bound keeps straight edges from
// folding back on themselves even where a patch is completely occluded.
fn aggregate(costs: &[Costs], reverse: bool) -> Vec<Costs> {
    let mut out = vec![[0.; D]; N];
    let mut prev: Costs = [0.; D];
    for step in 0..N * 2 {
        let i = if reverse { N - 1 - step % N } else { step % N };
        let mut floor = f32::INFINITY;
        for k in 0usize..D {
            let change = prev[k.saturating_sub(1)].min(prev[(k + 1).min(D - 1)]) + 1.25;
            out[i][k] = prev[k].min(change);
            floor = floor.min(out[i][k] + costs[i][k]);
        }
        prev = std::array::from_fn(|k| out[i][k] + costs[i][k] - floor);
    }
    out
}
fn field(costs: &[Costs]) -> Vec<f32> {
    let (a, b) = rayon::join(|| aggregate(costs, false), || aggregate(costs, true));
    let mut raw = vec![0.; N];
    for i in 0..N {
        let scores: Costs = std::array::from_fn(|k| a[i][k] + b[i][k] + costs[i][k]);
        let best = (0..D)
            .min_by(|&l, &r| scores[l].total_cmp(&scores[r]))
            .unwrap();
        let mut offset = 0.;
        if best > 0 && best < D - 1 {
            let (l, r) = (scores[best - 1], scores[best + 1]);
            offset = ((l - r) * 0.5 / (l + r - 2. * scores[best]).max(1e-6)).clamp(-0.5, 0.5);
        }
        raw[i] = (best as f32 + offset - ZERO as f32) * STEP
    }
    // Smooth subpixel jitter over the circular boundary.
    (0..N)
        .map(|i| {
            (0..13)
                .map(|k| raw[(i + N + k - 6) % N] * (7 - k.abs_diff(6)) as f32)
                .sum::<f32>()
                / 49.
        })
        .collect()
}
fn refine(strip: &[Row], offsets: &[f32]) -> Vec<f32> {
    let mut update = vec![0.; N];
    for i in 0..N {
        let shift = offsets[i] / STEP;
        let mut best = f32::INFINITY;
        for k in -6..=6 {
            let delta = k as f32 * 0.5;
            let d = shift + delta;
            let mut cost = 0.014 * delta * delta;
            for j in 0..3 {
                let row = &strip[(i + N + j - 1) % N];
                for x in -3..=3 {
                    let p = HALF as f32 + x as f32;
                    let sample = |a: &[f32; W], pos: f32| {
                        let n = pos as usize;
                        a[n] + (a[n + 1] - a[n]) * pos.fract()
                    };
                    let r = (sample(&row[0], p - d) - sample(&row[1], p + d)).abs();
                    cost += r.min(0.13) * (1. - 0.15 * (x as f32).abs());
                }
            }
            if cost < best {
                best = cost;
                update[i] = delta
            }
        }
    }
    (0..N)
        .map(|i| {
            (offsets[i]
                + STEP * (update[(i + N - 1) % N] + 2. * update[i] + update[(i + 1) % N]) / 4.)
                .clamp(-(ZERO as f32) * STEP, (D - ZERO - 1) as f32 * STEP)
        })
        .collect()
}
// A circular displacement and a separate seam location. Bias the cut
// toward nearby regions where the warped lenses agree. It avoids blending
// two different depths together at an occlusion.
fn cut(strip: &[Row], offsets: &[f32], prev: Option<&Flow>) -> Vec<f32> {
    const K: usize = SEARCH * 2 + 1;
    let mut costs = vec![[0.; K]; N];
    costs.par_iter_mut().enumerate().for_each(|(i, items)| {
        let shift = offsets[i] / STEP;
        let sample = |lens: usize, x: f32| {
            let pos = HALF as f32 + x + if lens == 0 { -shift } else { shift };
            let p = pos as usize;
            let a = &strip[i][lens];
            a[p] + pos.fract() * (a[p + 1] - a[p])
        };
        let error: [f32; K + 4] = std::array::from_fn(|k| {
            let x = k as f32 - (SEARCH + 2) as f32;
            (sample(0, x) - sample(1, x)).abs().min(0.18)
        });
        for (k, score) in items.iter_mut().enumerate() {
            let x = k as f32 - SEARCH as f32;
            *score = error[k..k + 5].iter().sum();
            *score += 0.003 * x.abs();
            if let Some(p) = prev {
                *score += 0.007 * (x - p.1[i] / STEP).abs().min(4.)
            }
        }
    });
    // Shortest path with one warmup lap, then backtrack.
    let mut links = vec![[0usize; K]; N];
    let mut last = [0f32; K];
    for t in 0..2 * N {
        let i = t % N;
        last = std::array::from_fn(|k| {
            let mut best = k;
            for n in k.saturating_sub(1)..=(k + 1).min(K - 1) {
                if last[n] + 0.075 * (n.abs_diff(k) as f32)
                    < last[best] + 0.075 * (best.abs_diff(k) as f32)
                {
                    best = n
                }
            }
            links[i][k] = best;
            costs[i][k] + last[best] + 0.075 * best.abs_diff(k) as f32
        });
    }
    let mut k = (0..K).min_by(|&a, &b| last[a].total_cmp(&last[b])).unwrap();
    let mut path = vec![0.; N];
    for i in (0..N).rev() {
        path[i] = (k as f32 - SEARCH as f32) * STEP;
        k = links[i][k];
    }
    (0..N)
        .map(|i| (0..7).map(|n| path[(i + N + n - 3) % N]).sum::<f32>() / 7.)
        .collect()
}
#[derive(Clone, Default)]
pub struct Flow(pub Vec<f32>, pub Vec<f32>);
impl Flow {
    pub fn new(frame: &Frame, rig: &Rig, enabled: bool) -> Self {
        if enabled && rig.projection == 0. {
            Self::estimate(frame, rig, None)
        } else {
            Self::default()
        }
    }
    fn estimate(frame: &Frame, rig: &Rig, previous: Option<&Flow>) -> Self {
        let points = rig.strip.get_or_init(|| {
            (0..N)
                .into_par_iter()
                .map(|i| coordinates(rig, i))
                .collect()
        });
        let (strip, rows): (Vec<_>, Vec<_>) = points
            .par_iter()
            .map(|coords| {
                let line = if frame.deep {
                    row::<true>(frame, coords)
                } else {
                    row::<false>(frame, coords)
                };
                (line, partial(&line))
            })
            .unzip();
        let costs: Vec<_> = (0..N)
            .into_par_iter()
            .map(|i| matching_costs(&rows, i))
            .collect();
        let offsets = field(&costs);
        // Recover small residual disparities on thin features after the
        // wide-window depth solve. A narrow robust patch limits contamination
        // from the other depth at an occlusion. Bound the extra warp.
        let mut offsets = refine(&strip, &offsets);
        if let Some(prev) = previous {
            for (i, x) in offsets.iter_mut().enumerate() {
                let old = prev.0[i];
                let index = |d: f32| ((d / STEP + ZERO as f32).round() as usize).min(D - 1);
                // Strong evidence of a different depth releases the history
                // immediately, rather than trailing a moving object.
                let gain = (costs[i][index(old)] - costs[i][index(*x)]).max(0.);
                let history = 0.78 / (1. + gain * 2.5 + ((*x - old) / 0.012).powi(2));
                *x += history * (old - *x)
            }
        }
        let seam = cut(&strip, &offsets, previous);
        Self(offsets, seam)
    }
    pub fn warp(&self, v: Vec3) -> (f32, f32) {
        if self.0.is_empty() || v.y.abs() >= 0.19 {
            return (0., 0.);
        }
        let p = (v.z.atan2(v.x) / TAU + 1.) * N as f32;
        let i = p as usize;
        let a = self.0[i % N];
        let b = self.0[(i + 1) % N];
        let t = ((0.19 - v.y.abs()) / 0.15).clamp(0., 1.);
        let c = self.1[i % N];
        (
            (a + (b - a) * p.fract()) * t * t * (3. - 2. * t),
            c + (self.1[(i + 1) % N] - c) * p.fract(),
        )
    }
    pub fn rays(&self, v: Vec3) -> [Vec3; 2] {
        let off = Vec3::Y * self.warp(v).0;
        [v - off, v + off]
    }
}
#[derive(Clone, Default)]
pub struct History(Option<(usize, Flow)>);
impl History {
    pub fn at(&mut self, frame: &Frame, rig: &Rig, index: usize, enabled: bool) -> &Flow {
        let enabled = enabled && rig.projection == 0.;
        if !self
            .0
            .as_ref()
            .is_some_and(|(f, flow)| *f == index && flow.0.is_empty() != enabled)
        {
            let prev = self
                .0
                .as_ref()
                .filter(|(f, v)| *f + 1 == index && !v.0.is_empty())
                .map(|(_, v)| v);
            let flow = if enabled {
                Flow::estimate(frame, rig, prev)
            } else {
                Flow::default()
            };
            self.0 = Some((index, flow));
        }
        &self.0.as_ref().unwrap().1
    }
}
pub fn metrics(frame: &Frame, rig: &Rig, flow: &Flow) -> (f32, f32) {
    let mut sum = Vec2::ZERO;
    for i in 0..4096 {
        let (s, c) = (i as f32 * TAU / 4096.).sin_cos();
        let v = Vec3::new(c, 0., s);
        let error = |rays: [Vec3; 2]| {
            let colors: [Vec3; 2] = std::array::from_fn(|j| {
                let lens = &rig.lenses[j];
                let (uv, _) = lens.project(lens.rotation * rays[j].normalize());
                frame.sample::<true>(uv, j)
            });
            (colors[0] - colors[1]).abs().element_sum() / 3.
        };
        sum += Vec2::new(error([v, v]), error(flow.rays(v)))
    }
    (sum * 255. / 4096.).into()
}
#[test]
fn translated_texture() {
    let mut line = [[0.; W]; 2];
    for x in 0..W {
        line[0][x] = ((x * 17 % 23) as f32 / 23.).powi(2);
        if x >= 6 {
            line[1][x] = line[0][x - 6]
        }
    }
    assert!(
        (field(&vec![matching_costs(&vec![partial(&line); N], 0); N])[0] - 3. * STEP).abs() < STEP
    );
    assert_eq!(
        field(&vec![
            matching_costs(
                &vec![partial(&[[0.5; W]; 2]); N],
                N - 1
            );
            N
        ])[0],
        0.
    );
}
#[test]
fn near_seam_refinement_stays_inside_strip() {
    let strip = vec![[[0.; W]; 2]; N];
    for d in [-(ZERO as f32) * STEP, (D - ZERO - 1) as f32 * STEP] {
        let offsets = refine(&strip, &vec![d; N]);
        let seam = cut(&strip, &offsets, None);
        assert_eq!(seam, vec![0.; N]);
    }
}
