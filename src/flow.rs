//! Local optical flow along the circular seam. The lenses lie on the Y axis,
//! so epipolar lines become rows in this XZ-ring parameterization. Estimate
//! the displacement at the midpoint, rather than privileging either lens.
use crate::{djmd::Rig, video::Frame};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::f32::consts::TAU;

const STEP: f32 = 0.002;
pub(crate) const N: usize = 1024;
const _: () = assert!(N.is_power_of_two()); // stitch.wgsl ring index mask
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
// The coarse P010 solve uses the same 133,120 bilinear samples on
// every frame. Cache positions only, never frame data or buffer pointers.
#[derive(Debug, Clone, Copy)]
struct Tap {
    byte: u32,
    x: f32,
    y: f32,
}
#[derive(Debug)]
pub(crate) struct LumaPlan {
    side: usize,
    paired: bool,
    rows: Vec<[[Tap; W]; 2]>,
}
impl LumaPlan {
    fn new(frame: &Frame, points: &Strip) -> Self {
        let side = frame.side;
        let paired = !frame.right.is_empty();
        let pitch = if paired { side } else { 2 * side };
        let n = side as f32;
        let rows = points
            .par_iter()
            .with_min_len(32)
            .map(|coords| {
                std::array::from_fn(|lens| {
                    let origin = if paired { 0 } else { lens * side };
                    coords[lens].map(|uv| {
                        let pt = (uv * n - 0.5).clamp(Vec2::ZERO, Vec2::splat(n - 1.001));
                        let byte = (2 * (origin + pt.x as usize + pt.y as usize * pitch)) as u32;
                        Tap {
                            byte,
                            x: pt.x.fract(),
                            y: pt.y.fract(),
                        }
                    })
                })
            })
            .collect();
        Self { side, paired, rows }
    }
    fn row(&self, frame: &Frame, i: usize) -> Row {
        let pitch = self.side * if self.paired { 2 } else { 4 };
        std::array::from_fn(|lens| {
            let bytes = if self.paired && lens == 1 {
                &frame.right
            } else {
                &frame.data
            };
            self.rows[i][lens].map(|Tap { byte, x, y }| {
                let pair = |k: usize| {
                    let p = u32::from_le_bytes(bytes[k..k + 4].try_into().unwrap());
                    ((p >> 6) & 1023) as f32 * (1. - x) + (p >> 22) as f32 * x
                };
                let k = byte as usize;
                (pair(k) * (1. - y) + pair(k + pitch) * y - 64.) / 876.
            })
        })
    }
}
type Costs = [f32; D];
// Each row contributes to five overlapping supports. Evaluate its patch
// errors once, then gather the five partial sums around the seam.
fn partial([a, b]: &Row) -> (Costs, Costs) {
    let mut errors = [0.; D];
    let mut texture = [0.; D];
    // Traverse candidate disparities together, keeping the reduction
    // order within each patch while allowing SIMD across candidates.
    for x in HALF - 6..=HALF + 6 {
        for k in 0..D {
            let (u, v) = (x + ZERO - k, x + k - ZERO);
            let da = a[u + 1] - a[u - 1];
            let db = b[v + 1] - b[v - 1];
            texture[k] += da.abs().min(db.abs()).min(0.1);
            errors[k] += (a[u] - b[v]).abs().min(0.16) + 0.35 * (da - db).abs().min(0.12);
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
        // Once a row on the second lap exactly matches its first pass,
        // the recurrence has identical inputs for the rest of the ring.
        // Check periodically to avoid comparing all disparities every row.
        let checkpoint = step >= N && step.is_multiple_of(16);
        let first = if checkpoint { Some(out[i]) } else { None };
        // Independent lanes avoid a serial minimum dependency across
        // every disparity in both passes around the seam.
        let mut minima = [f32::INFINITY; 4];
        for k in 0usize..D {
            let change = prev[k.saturating_sub(1)].min(prev[(k + 1).min(D - 1)]) + 1.25;
            out[i][k] = prev[k].min(change);
            minima[k % 4] = minima[k % 4].min(out[i][k] + costs[i][k]);
        }
        if first.is_some_and(|row| row == out[i]) {
            break;
        }
        let floor = minima[0].min(minima[1]).min(minima[2].min(minima[3]));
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
    // Each row reads a fixed three-row halo. Write disjoint blocks and
    // defer the circular smoothing until all candidates are complete.
    let mut update = vec![0.; N];
    update
        .par_iter_mut()
        .with_min_len(32)
        .enumerate()
        .for_each(|(i, value)| {
            let shift = offsets[i] / STEP;
            let mut best = f32::INFINITY;
            // Try the coarse solution first. Its cost bounds all remaining
            // searches, especially in uniform snow and sky. Resolve equal
            // costs toward the lower disparity just like a left-to-right scan.
            for k in [0, -1, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6] {
                let delta = k as f32 * 0.5;
                let d = shift + delta;
                let mut cost = 0.014 * delta * delta;
                // Each candidate has constant interpolation weights over
                // its entire 7x3 support. Reject candidates by their lower bound.
                if cost > best {
                    break;
                }
                let p = (HALF - 3) as f32;
                let (l, r) = (p - d, p + d);
                let (a, b) = (l.fract(), r.fract());
                for j in 0..3 {
                    let row = &strip[(i + N + j - 1) % N];
                    let left = &row[0][l as usize..][..8];
                    let right = &row[1][r as usize..][..8];
                    for x in 0usize..7 {
                        let u = left[x] + a * (left[x + 1] - left[x]);
                        let v = right[x] + b * (right[x + 1] - right[x]);
                        cost += (u - v).abs().min(0.13) * (1. - 0.15 * x.abs_diff(3) as f32);
                    }
                }
                if cost < best || (cost == best && delta < *value) {
                    best = cost;
                    *value = delta
                }
            }
        });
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
fn cut(strip: &[Row], offsets: &[f32], prev: Option<&[Prior]>) -> Vec<f32> {
    const K: usize = SEARCH * 2 + 1;
    let mut costs = vec![[0.; K]; N];
    costs
        .par_iter_mut()
        .with_min_len(32)
        .enumerate()
        .for_each(|(i, items)| {
            let shift = offsets[i] / STEP;
            let sample = |lens: usize, x: f32| {
                let pos = HALF as f32 + x + if lens == 0 { -shift } else { shift };
                let p = pos as usize;
                let a = &strip[i][lens];
                a[p] + pos.fract() * (a[p + 1] - a[p])
            };
            // Prefer cutting beside thin features, even when both lenses
            // agree at the center of an edge. Steering across the edge on
            // consecutive frames can make a branch or pole flicker.
            let taps: [[f32; 2]; K + 4] = std::array::from_fn(|k| {
                let x = k as f32 - (SEARCH + 2) as f32;
                [sample(0, x), sample(1, x)]
            });
            let error = taps.map(|[a, b]| (a - b).abs().min(0.18));
            for (k, score) in items.iter_mut().enumerate() {
                let x = k as f32 - SEARCH as f32;
                // A thin branch can have the same background on both sides.
                // Bound the contrast over the whole footprint of the cut so
                // opposite slopes cannot cancel each other at its center.
                let edge = |lens: usize| {
                    let [a, b, c] = [taps[k + 1][lens], taps[k + 2][lens], taps[k + 3][lens]];
                    a.max(b).max(c) - a.min(b).min(c)
                };
                *score = (error[k] + error[k + 4]) * 0.3
                    + error[k + 1]
                    + error[k + 3]
                    + 2.4 * error[k + 2];
                *score += 0.9 * (edge(0) + edge(1)).min(0.4);
                *score += 0.003 * x.abs();
                if let Some(p) = prev {
                    *score += 0.007 * p[i].trust * (x - p[i].field.y / STEP).abs().min(4.)
                }
            }
        });
    // Shortest path with one warmup lap, then backtrack.
    const {
        assert!(K <= u8::MAX as usize);
    }
    let mut links = vec![[0u8; K]; N];
    let mut last = [0f32; K];
    for t in 0..2 * N {
        let i = t % N;
        last = std::array::from_fn(|k| {
            // Only three predecessors are legal. Keep a straight path
            // on a tie, then prefer the lower index as before.
            let mut best = k;
            if k > 0 && last[k - 1] + 0.075 < last[k] {
                best = k - 1;
            }
            if k + 1 < K && last[k + 1] + 0.075 < last[best] + 0.075 * best.abs_diff(k) as f32 {
                best = k + 1;
            }
            if t >= N {
                links[i][k] = best as u8;
            }
            costs[i][k] + last[best] + 0.075 * best.abs_diff(k) as f32
        });
    }
    let mut k = (0..K).min_by(|&a, &b| last[a].total_cmp(&last[b])).unwrap();
    let mut path = vec![0.; N];
    for i in (0..N).rev() {
        path[i] = (k as f32 - SEARCH as f32) * STEP;
        k = links[i][k] as usize;
    }
    smooth_cut(&path)
}

fn smooth_cut(path: &[f32]) -> Vec<f32> {
    // Smooth the cut around the circular boundary without giving a
    // distant branch as much influence as the selected center row.
    (0..N)
        .map(|i| {
            (0..7)
                .map(|n| path[(i + N + n - 3) % N] * (4 - n.abs_diff(3)) as f32)
                .sum::<f32>()
                / 16.
        })
        .collect()
}
// The calibrated epipolar solve estimates the normal component of
// disparity. At 4K a one-pixel tangential mismatch still doubles fine
// branches. Re-sample only a very thin strip at four times the angular
// resolution, using the original luma instead of upsampling the first pass.
const SUB: usize = 4;
const RING: usize = N * SUB;
type Patch = [[f32; 5]; 2];

fn band<const DEEP: bool>(
    frame: &Frame,
    points: &Strip,
    offsets: &[f32],
    seam: &[f32],
) -> Vec<Patch> {
    (0..RING)
        .into_par_iter()
        .with_min_len(128)
        .map(|i| {
            let a = i / SUB;
            let b = (a + 1) % N;
            let t = (i % SUB) as f32 / SUB as f32;
            let lerp = |field: &[f32]| (field[a] + t * (field[b] - field[a])) / STEP;
            let center = HALF as f32 + lerp(seam);
            let shift = lerp(offsets);
            std::array::from_fn(|lens| {
                let x = center + if lens == 0 { -shift } else { shift };
                let col = x.floor() as usize;
                std::array::from_fn(|k| {
                    let j = col + k - 2;
                    let uv = |r: usize| {
                        let line = &points[r][lens];
                        line[j].lerp(line[j + 1], x.fract())
                    };
                    frame.luma::<DEEP>(uv(a).lerp(uv(b), t), lens)
                })
            })
        })
        .collect()
}

// Rows wrap through the poles of the seam ring. Compare symmetric
// shifts so changing which lens owns the cut doesn't move the subject.
fn tangents(samples: &[Patch]) -> Vec<f32> {
    let partial: Vec<[f32; 7]> = (0..RING)
        .into_par_iter()
        .with_min_len(128)
        .map(|i| {
            std::array::from_fn(|k| {
                let a = samples[(i + RING + 3 - k) % RING][0];
                let b = samples[(i + RING + k - 3) % RING][1];
                (0..5).map(|x| (a[x] - b[x]).abs().min(0.12)).sum::<f32>()
            })
        })
        .collect();
    let raw: Vec<_> = (0..N)
        .into_par_iter()
        .with_min_len(32)
        .map(|i| {
            let mut cost: [f32; 7] = std::array::from_fn(|k| 0.07 * (k as f32 - 3.).powi(2));
            for j in 0..19 {
                let v = &partial[(i * SUB + RING + j - 9) % RING];
                for k in 0..7 {
                    cost[k] += v[k];
                }
            }
            let best = (0..7)
                .min_by(|&a, &b| cost[a].total_cmp(&cost[b]))
                .unwrap()
                .clamp(1, 5);
            let (l, m, r) = (cost[best - 1], cost[best], cost[best + 1]);
            let sub = (0.5 * (l - r) / (l + r - 2. * m).max(1e-6)).clamp(-0.5, 0.5);
            (best as f32 - 3. + sub) * TAU / RING as f32
        })
        .collect();
    (0..N)
        .map(|i| {
            (0..7)
                .map(|j| raw[(i + N + j - 3) % N] * (4 - j.abs_diff(3)) as f32)
                .sum::<f32>()
                / 16.
        })
        .collect()
}

// The circular search and tangential search see different pixels at
// oblique edges. Solve one joint subpixel step at the actual cut using
// symmetric image derivatives. Emphasize the cut itself and keep the
// window short so branches do not inherit disparity from the background.
// The ridge holds the coarse solution in untextured or ambiguous regions.
fn align(samples: &[Patch], tangent: &[f32]) -> Vec<Patch> {
    let patch = |i: usize, lens: usize, d: f32| {
        let p = (RING + i).wrapping_add_signed(d.floor() as isize) % RING;
        let a = samples[p][lens];
        let b = samples[(p + 1) % RING][lens];
        let t = d - d.floor();
        std::array::from_fn::<_, 5, _>(|x| a[x] + (b[x] - a[x]) * t)
    };
    (0..RING)
        .into_par_iter()
        .with_min_len(128)
        .map(|i| {
            let j = i / SUB;
            let t = (i % SUB) as f32 / SUB as f32;
            let d = (tangent[j] + (tangent[(j + 1) % N] - tangent[j]) * t) * RING as f32 / TAU;
            [patch(i, 0, -d), patch(i, 1, d)]
        })
        .collect()
}

fn polish(aligned: &[Patch], offsets: &mut [f32], tangent: &mut [f32], bias: &[f32]) {
    // Neighboring windows overlap. Apply the bounded step directly at
    // each knot so a depth edge doesn't drag the next surface with it.
    offsets
        .par_iter_mut()
        .zip(tangent.par_iter_mut())
        .enumerate()
        .with_min_len(32)
        .for_each(|(i, (offset, t))| {
            let (mut xx, mut yy, mut xy, mut xe, mut ye) = (0.0015, 0.0015, 0., 0., 0.);
            for j in 0..7 {
                let k = (i * SUB + RING + j - 3) % RING;
                let [a, b] = aligned[k];
                let up = aligned[(k + 1) % RING];
                let down = aligned[(k + RING - 1) % RING];
                for x in 1..4 {
                    let e = a[x] - b[x] - 2. * bias[i];
                    let u = (a[x + 1] - a[x - 1] + b[x + 1] - b[x - 1]) * 0.5;
                    let v = (up[0][x] - down[0][x] + up[1][x] - down[1][x]) * 0.5;
                    // At depth boundaries give the actual cut more weight
                    // than samples from either side of it.
                    // Detail a few rows away can belong to a different
                    // surface (e.g. a branch across a skier). Taper the
                    // outer rows while keeping the total support weight.
                    let vertical = [0.35, 0.75, 1.5, 1.8, 1.5, 0.75, 0.35][j];
                    let w =
                        vertical * (if x == 2 { 3.25 } else { 0.125 }) / (1. + (e / 0.06).powi(2));
                    xx += w * u * u;
                    yy += w * v * v;
                    xy += w * u * v;
                    xe += w * u * e;
                    ye += w * v * e;
                }
            }
            let denom = xx * yy - xy * xy;
            let d = (Vec2::new(yy * xe - xy * ye, xx * ye - xy * xe) / denom).clamp_length_max(0.8);
            *offset =
                (*offset + d.x * STEP).clamp(-(ZERO as f32) * STEP, (D - ZERO - 1) as f32 * STEP);
            *t = (*t + d.y * TAU / RING as f32).clamp(-0.005, 0.005);
        });
}

// Low frequency brightness differences in flat snow or sky show up as
// a hard exposure step. Suppress outliers at occlusions and split the
// correction between lenses. Do not shift chroma or the body of the image.
struct Balance {
    // Geometry uses only low frequencies so the local blend cannot
    // explain away a misaligned feature as a change in exposure.
    broad: Vec<f32>,
    blend: Vec<f32>,
}
fn balance(aligned: &[Patch]) -> Balance {
    // Use every row of the aligned overlap, not just the center of each
    // coarse cell. Bound each sample before filtering so a branch visible
    // in only one lens cannot set exposure across the surrounding snow.
    let residual: Vec<f32> = (0..N)
        .map(|i| {
            let mut sum = 0.;
            for k in 0..=SUB {
                let [a, b] = aligned[(RING + i * SUB + k - SUB / 2) % RING];
                let weight = if k == 0 || k == SUB { 0.5 } else { 1. };
                for j in 0..5 {
                    sum += weight * (a[j] - b[j]).clamp(-0.06, 0.06);
                }
            }
            sum / (5 * SUB) as f32
        })
        .collect();
    // Follow local changes in exposure (snow to trees) with a short
    // triangular window. Keep the wide estimate where narrow support
    // would turn an occluding branch into a brightness stripe.
    const WIDTH: usize = 8;
    let local: Vec<_> = (0..N)
        .map(|i| {
            let a = residual[(i + N - 1) % N];
            let b = residual[(i + 1) % N];
            residual[i].clamp(a.min(b), a.max(b))
        })
        .collect();
    let (broad, blend) = (0..N)
        .map(|i| {
            let mut wide = 0.;
            let mut near = 0.;
            for j in 1..2 * WIDTH {
                let d = j.abs_diff(WIDTH);
                let x = residual[(i + N + j - WIDTH) % N];
                wide += x * (WIDTH - d) as f32;
                near += local[(i + N + j - WIDTH) % N] * (3usize.saturating_sub(d)) as f32;
            }
            wide /= (2 * WIDTH * WIDTH) as f32;
            near /= 18.;
            let delta = near - wide;
            // Reduce the lag across a consistent change in exposure.
            // Obscured detail has weak support in the neighboring rows.
            let agreement = (local[(i + N - 1) % N] - local[(i + 1) % N]).abs();
            let scale = 0.008 + 0.008 / (1. + (agreement / 0.012).powi(2));
            (wide, wide + delta / (1. + (delta / scale).powi(2)))
        })
        .unzip();
    Balance { broad, blend }
}

// Transform the current seam into the previous camera frame. Reuse a
// prior only where the old overlap still contains the same direction.
struct Prior {
    field: glam::Vec4,
    trust: f32,
}
fn transport(prev: &Flow, rotation: glam::Quat) -> Vec<Prior> {
    let x = rotation * Vec3::X;
    let z = rotation * Vec3::Z;
    (0..N)
        .map(|i| {
            let (s, c) = (i as f32 * TAU / N as f32).sin_cos();
            let p = c * x + s * z;
            Prior {
                field: prev.lookup(p),
                trust: (1. - (p.y / 0.035).powi(2)).max(0.),
            }
        })
        .collect()
}

/// Per-row [normal disparity, cut location, tangent disparity, luma offset].
#[derive(Clone, Default)]
pub struct Flow(pub(crate) Vec<[f32; 4]>);
impl Flow {
    pub fn new(frame: &Frame, rig: &Rig, enabled: bool) -> Self {
        if enabled && rig.projection == 0. {
            Self::estimate(frame, rig, None)
        } else {
            Self::default()
        }
    }
    fn estimate(frame: &Frame, rig: &Rig, previous: Option<&[Prior]>) -> Self {
        let points = rig.strip.get_or_init(|| {
            (0..N)
                .into_par_iter()
                .with_min_len(32)
                .map(|i| coordinates(rig, i))
                .collect()
        });
        // A proxy can share the rig with the master. Never use a plan
        // made for a different row stride or packed/paired lens layout.
        let plan = (frame.p010 && frame.side <= 32768)
            .then(|| rig.luma_plan.get_or_init(|| LumaPlan::new(frame, points)))
            .filter(|p| p.side == frame.side && p.paired != frame.right.is_empty());
        let (strip, rows): (Vec<_>, Vec<_>) = points
            .par_iter()
            .with_min_len(32)
            .enumerate()
            .map(|(i, coords)| {
                let line = if let Some(p) = plan {
                    p.row(frame, i)
                } else if frame.deep {
                    row::<true>(frame, coords)
                } else {
                    row::<false>(frame, coords)
                };
                (line, partial(&line))
            })
            .unzip();
        let costs: Vec<_> = (0..N)
            .into_par_iter()
            .with_min_len(32)
            .map(|i| matching_costs(&rows, i))
            .collect();
        let offsets = field(&costs);
        // Recover small residual disparities on thin features after the
        // wide-window depth solve. A narrow robust patch limits contamination
        // from the other depth at an occlusion. Bound the extra warp.
        let mut offsets = refine(&strip, &offsets);
        if let Some(prev) = previous {
            for (i, x) in offsets.iter_mut().enumerate() {
                let old = prev[i].field.x;
                let index = |d: f32| ((d / STEP + ZERO as f32).round() as usize).min(D - 1);
                // Strong evidence of a different depth releases the history
                // immediately, rather than trailing a moving object.
                let gain = (costs[i][index(old)] - costs[i][index(*x)]).max(0.);
                let history =
                    0.78 * prev[i].trust / (1. + gain * 2.5 + ((*x - old) / 0.012).powi(2));
                *x += history * (old - *x)
            }
        }
        let seam = cut(&strip, &offsets, previous);
        let samples = if frame.deep {
            band::<true>(frame, points, &offsets, &seam)
        } else {
            band::<false>(frame, points, &offsets, &seam)
        };
        let mut tangent = tangents(&samples);
        if let Some(prev) = previous {
            for (i, t) in tangent.iter_mut().enumerate() {
                let diff = prev[i].field.z - *t;
                *t += prev[i].trust * 0.65 * diff / (1. + (diff / 0.0016).powi(2));
            }
        }
        let aligned = align(&samples, &tangent);
        let bias = balance(&aligned);
        polish(&aligned, &mut offsets, &mut tangent, &bias.broad);
        Self(
            (0..N)
                .map(|i| {
                    let mut value = bias.blend[i];
                    if let Some(p) = previous {
                        // Release a transported estimate on a sudden change
                        // of exposure, e.g. crossing from sky into trees.
                        let delta = p[i].field.w - value;
                        value += 0.55 * p[i].trust * delta / (1. + (delta / 0.012).powi(2));
                    }
                    [offsets[i], seam[i], tangent[i], value]
                })
                .collect(),
        )
    }
    fn lookup(&self, v: Vec3) -> glam::Vec4 {
        let p = (v.z.atan2(v.x) / TAU + 1.) * N as f32;
        let i = p as usize;
        let a = glam::Vec4::from_array(self.0[i % N]);
        let b = glam::Vec4::from_array(self.0[(i + 1) % N]);
        a.lerp(b, p.fract())
    }
    pub(crate) fn correction(&self, v: Vec3) -> (Vec3, f32, f32) {
        if self.0.is_empty() || v.y.abs() >= 0.19 {
            return (Vec3::ZERO, 0., 0.);
        }
        let f = self.lookup(v);
        let t = ((0.19 - v.y.abs()) / 0.15).clamp(0., 1.);
        let w = t * t * (3. - 2. * t);
        (Vec3::new(-v.z * f.z, f.x, v.x * f.z) * w, f.y, f.w * w)
    }
    pub fn warp(&self, v: Vec3) -> (f32, f32) {
        let (off, cut, _) = self.correction(v);
        (off.y, cut)
    }
    pub fn rays(&self, v: Vec3) -> [Vec3; 2] {
        let off = self.correction(v).0;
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
                .map(|(f, v)| transport(v, rig.pose(*f, 2) * rig.pose(index, 2).inverse()));
            let flow = if enabled {
                Flow::estimate(frame, rig, prev.as_deref())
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
    for i in 0..RING {
        let (s, c) = (i as f32 * TAU / RING as f32).sin_cos();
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
    (sum * 255. / RING as f32).into()
}
#[test]
fn converged_aggregation_matches_two_full_laps() {
    // Include flat plateaus, depth changes, and a jump across the wrap.
    let costs: Vec<Costs> = (0..N)
        .map(|i| {
            std::array::from_fn(|k| {
                if i % 173 < 40 {
                    0.
                } else {
                    (i * 37 + k * 71 + i * k) as f32 % 91. / 31.
                }
            })
        })
        .collect();
    for reverse in [false, true] {
        let actual = aggregate(&costs, reverse);
        let mut state = [0f32; D];
        for step in 0..2 * N {
            let i = if reverse { N - 1 - step % N } else { step % N };
            let row: Costs = std::array::from_fn(|k| {
                let neighbor = state[k.saturating_sub(1)].min(state[(k + 1).min(D - 1)]);
                state[k].min(neighbor + 1.25)
            });
            if step >= N {
                assert_eq!(row, actual[i]);
            }
            state = std::array::from_fn(|k| row[k] + costs[i][k]);
            let min = state.into_iter().fold(f32::INFINITY, f32::min);
            state = state.map(|cost| cost - min);
        }
    }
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
/// Lens disagreement at RING directions along the actual moving cut,
/// before the color grade. Phase-offset from the solver's sample grid.
#[derive(Debug, serde::Serialize)]
pub struct SeamMetrics {
    pub raw_mae: f32,
    pub warped_mae: f32,
    pub balanced_mae: f32,
    pub p95: f32,
}
/// Compare both lenses on the selected cut before and after each correction.
/// Sample between fit locations so the residual includes interpolation error.
pub fn seam_metrics(frame: &Frame, rig: &Rig, flow: &Flow) -> SeamMetrics {
    let mut raw = 0.;
    let mut warped = 0.;
    let mut sum = 0.;
    let mut residual = Vec::with_capacity(RING);
    for i in 0..RING {
        let (s, c) = ((i as f32 + 0.5) * TAU / RING as f32).sin_cos();
        let v = Vec3::new(c, 0., s);
        let (offset, cut, bias) = flow.correction(v);
        let point = Vec3::new(
            c * (1. - cut * cut).sqrt(),
            cut,
            s * (1. - cut * cut).sqrt(),
        );
        let diff = |offset: Vec3| {
            let luma = |j: usize, v: Vec3| {
                let l = &rig.lenses[j];
                let (uv, _) = l.project(l.rotation * v.normalize());
                if frame.deep {
                    frame.luma::<true>(uv, j)
                } else {
                    frame.luma::<false>(uv, j)
                }
            };
            luma(0, point - offset) - luma(1, point + offset)
        };
        raw += diff(Vec3::ZERO).abs();
        let error = diff(offset);
        warped += error.abs();
        let corrected = (error - 2. * bias).abs();
        sum += corrected;
        residual.push(corrected);
    }
    let scale = 255. / RING as f32;
    let p95 = *residual
        .select_nth_unstable_by(RING * 95 / 100, f32::total_cmp)
        .1
        * 255.;
    SeamMetrics {
        raw_mae: raw * scale,
        warped_mae: warped * scale,
        balanced_mae: sum * scale,
        p95,
    }
}

#[test]
fn tangent_shift_wraps_around_the_ring() {
    let signal = |i: usize| ((i % RING) as f32 * (TAU * 443. / RING as f32)).sin() * 0.25 + 0.5;
    let samples: Vec<Patch> = (0..RING)
        .map(|i| [[signal(i + 2); 5], [signal(i + RING - 2); 5]])
        .collect();
    let field = tangents(&samples);
    for d in field {
        assert!((d * RING as f32 / TAU - 2.).abs() < 0.2);
    }
}

#[test]
fn cut_avoids_thin_branches_with_identical_backgrounds() {
    let mut line = [0.8; W];
    line[HALF] = 0.15;
    let seam = cut(&vec![[line; 2]; N], &vec![0.; N], None);
    assert!(seam.iter().all(|v| v.abs() >= STEP * 1.99));
}

#[test]
fn cut_smoothing_preserves_a_local_detour_across_the_ring_origin() {
    let mut path = vec![0.; N];
    path[0] = STEP;
    let seam = smooth_cut(&path);
    assert!(seam[0] > seam[1] && seam[1] > seam[2] && seam[2] > seam[3]);
    assert_eq!(seam[4], 0.);
    for i in 1..=4 {
        assert_eq!(seam[i], seam[N - i]);
    }
    assert!((seam.iter().sum::<f32>() - STEP).abs() < 1e-7);
}

#[test]
fn cut_avoids_aligned_foreground_edges() {
    let mut line = [0.15; W];
    line[HALF..].fill(0.8);
    let strip = vec![[line; 2]; N];
    let seam = cut(&strip, &vec![0.; N], None);
    assert!(seam.iter().all(|v| v.abs() >= STEP * 0.99));
    assert!(seam.windows(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn flat_regions_limit_luma_and_avoid_motion() {
    let samples = vec![[[0.7; 5], [0.5; 5]]; RING];
    let field = tangents(&samples);
    assert!(field.iter().all(|&v| v == 0.));
    assert!(
        balance(&align(&samples, &field))
            .blend
            .iter()
            .all(|v| (*v - 0.03).abs() < 1e-6)
    );
    let flow = Flow(vec![[0.01, 0., 0.002, 0.02]; N]);
    assert_eq!(flow.correction(Vec3::Y), (Vec3::ZERO, 0., 0.));
    let moved = transport(&flow, glam::Quat::from_rotation_z(0.1));
    assert_eq!(moved[0].trust, 0.);
    assert!(moved[N / 4].trust > 0.999);
}

#[test]
fn joint_step_aligns_diagonal_detail_and_ignores_flat_snow() {
    let mut offsets = vec![0.; N];
    let mut tangent = vec![0.; N];
    let bias = vec![0.01; N];
    let flat = vec![[[0.42; 5], [0.4; 5]]; RING];
    polish(&flat, &mut offsets, &mut tangent, &bias);
    assert!(offsets.iter().chain(&tangent).all(|&v| v == 0.));
    // Two slopes avoid the aperture ambiguity of a single straight edge.
    let texture = |x: f32, y: f32| {
        0.4 + 0.15 * (0.8 * x + TAU * 311. * y / RING as f32).sin()
            + 0.12 * (0.65 * x - TAU * 503. * y / RING as f32).sin()
    };
    let patches: Vec<Patch> = (0..RING)
        .map(|i| {
            std::array::from_fn(|lens| {
                let sign = if lens == 0 { 1. } else { -1. };
                std::array::from_fn(|x| {
                    texture(x as f32 + sign * 0.25, i as f32 - sign * 0.18) + sign * 0.01
                })
            })
        })
        .collect();
    polish(&patches, &mut offsets, &mut tangent, &bias);
    for (u, v) in offsets.iter().zip(&tangent) {
        assert!((u / STEP - 0.25).abs() < 0.10);
        assert!((v * RING as f32 / TAU + 0.18).abs() < 0.10);
    }
}

#[test]
fn local_exposure_follows_short_bands_without_moving_the_warp() {
    let mut patch = vec![[[0.5; 5]; 2]; RING];
    // A short change in exposure straddling the zero-angle boundary.
    for j in 0..(4 * SUB + 1) {
        patch[(RING + j - 2 * SUB) % RING][0].fill(0.524);
    }
    let bias = balance(&patch);
    assert!(bias.broad[0] < bias.blend[0] && bias.blend[0] <= 0.012);
    assert!((bias.blend[1] - bias.blend[N - 1]).abs() < 1e-6);
    assert_eq!(bias.blend[N / 2], 0.);
    // An isolated outlier should be rejected by the three-row median.
    let mut single = vec![[[0.5; 5]; 2]; RING];
    for j in 0..SUB {
        single[j + SUB / 2][0].fill(1.);
    }
    let isolated = balance(&single);
    assert!(isolated.blend[1] < isolated.broad[1]);
}

#[test]
fn brightness_uses_subrows_and_limits_isolated_occlusions() {
    let mut patch = vec![[[0.5; 5]; 2]; RING];
    for row in patch.iter_mut().skip(1).step_by(SUB) {
        row[0].fill(0.54);
    }
    let field = balance(&patch).blend;
    assert!(field.iter().all(|b| (*b - 0.005).abs() < 1e-6));
    patch[0][0].fill(1.);
    let field = balance(&patch).blend;
    assert!(field[0] > 0.005 && field[0] < 0.006);
    assert_eq!(field[1], field[N - 1]);
}

#[test]
fn planned_p010_matches_scalar_at_edges_and_inside_each_lens() {
    let n = 30;
    let points: Strip = (0..8)
        .map(|i| {
            std::array::from_fn(|lens| {
                std::array::from_fn(|x| {
                    Vec2::new(x as f32 / 57. - 0.05, (i as f32 + lens as f32) / 6. - 0.1)
                })
            })
        })
        .collect();
    for paired in [false, true] {
        let bytes = |count: usize, seed: usize| {
            (0..count)
                .map(|x| ((x * 117 + x * x + seed) % 251) as u8)
                .collect()
        };
        let mut frame = Frame {
            id: 0,
            side: n,
            deep: false,
            p010: true,
            data: bytes(n * n * if paired { 3 } else { 6 }, 0),
            right: bytes(if paired { 3 * n * n } else { 0 }, 37),
        };
        let plan = LumaPlan::new(&frame, &points);
        for _ in 0..2 {
            for (i, line) in points.iter().enumerate() {
                assert_eq!(plan.row(&frame, i), row::<false>(&frame, line));
            }
            frame.data.reverse();
            frame.right.reverse();
        }
    }
}

#[test]
fn joint_step_prefers_the_surface_at_the_seam() {
    let patch: Vec<Patch> = (0..RING)
        .map(|i| {
            // A thin foreground object with a residual disparity opposite
            // to the background. Only the center three rows see the object.
            let delta = if i == RING - 1 || i <= 1 { 0.25 } else { -0.25 };
            std::array::from_fn(|j| {
                std::array::from_fn(|k| {
                    0.5 + 0.08 * (k as f32 - 2. + if j == 0 { delta } else { -delta })
                })
            })
        })
        .collect();
    let mut offsets = vec![0.; N];
    polish(&patch, &mut offsets, &mut vec![0.; N], &vec![0.; N]);
    assert!(offsets[0] > 0. && offsets[1] < 0. && offsets[N - 1] < 0.);
}
