//! Offline, guided reacquisition. Positions are in the leveled, initial
//! heading basis. Anchors can specify framing across a long absence without
//! asserting that the subject is visible there.
use crate::{
    edit::wrap,
    extensions::{Embedding, Model},
    media::{Clip, Decoder},
    track::{Grid, Track, angles, direction},
};
use anyhow::{Result, ensure};
use glam::{Vec2, Vec3};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Guide {
    frame: usize,
    pan: f32,
    tilt: f32,
    height: f32,
    visible: bool,
}
impl Guide {
    fn xyz(&self) -> Vec3 {
        Vec3::new(self.pan, self.tilt, self.height)
    }
}
fn slope(prev: Vec3, next: Vec3) -> Vec3 {
    let mut v = Vec3::ZERO;
    for i in 0..3 {
        if prev[i] * next[i] > 0. {
            v[i] = 2. * prev[i] * next[i] / (prev[i] + next[i])
        }
    }
    v
}
fn interpolate(g: &[Guide], k: usize, f: usize) -> Vec3 {
    let a = &g[k];
    let b = &g[k + 1];
    let span = (b.frame - a.frame) as f32;
    let t = (f - a.frame) as f32 / span;
    let secant = |i: usize| (g[i + 1].xyz() - g[i].xyz()) / (g[i + 1].frame - g[i].frame) as f32;
    let m = secant(k);
    let u = slope(secant(k.saturating_sub(1)), m);
    let v = slope(m, secant((k + 1).min(g.len() - 2)));
    a.xyz().lerp(b.xyz(), t * t * (3. - 2. * t)) + span * t * (1. - t) * ((1. - t) * u - t * v)
}

struct Candidate {
    delta: Vec2,
    z: Embedding,
}
fn candidates(c: &Clip, d: &Decoder, model: &Model, f: usize, p: Vec3) -> Vec<Candidate> {
    let center = direction(p.x, p.y);
    let step = Vec2::new(0.63, 1.) * p.z.to_radians() / 16.;
    let grid = Grid::sample(&d.frame, c, c.rig.pose(f, 2), center, step, 6);
    let mut out = Vec::with_capacity(25);
    for y in (-2..=2).map(|x| x * 3) {
        for x in (-2..=2).map(|x| x * 3) {
            let patch = grid.patch((6 + x) as usize, (6 + y) as usize);
            out.push(Candidate {
                delta: Vec2::new(x as f32, y as f32) * step,
                z: model.encode(&patch),
            })
        }
    }
    out
}
fn dot(a: &Embedding, b: &Embedding) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

// Compare both endpoints. Keep a motion prior through short occlusions. A
// zero quality sample is a camera path estimate, never a fresh observation.
pub fn solve(c: &Clip, mut g: Vec<Guide>, model: &Model) -> Result<Track> {
    ensure!(
        g.len() >= 2
            && g.last().unwrap().frame < c.frames
            && g.windows(2).all(|p| p[0].frame < p[1].frame),
        "Guides must be sorted inside the source"
    );
    for i in 0..g.len() {
        ensure!(
            (0.2..=75.).contains(&g[i].height) && g[i].tilt.abs() < 87. && g[i].pan.abs() < 3600.,
            "Invalid guide"
        );
        if i > 0 {
            g[i].pan = g[i - 1].pan + wrap(g[i].pan - g[i - 1].pan)
        }
    }
    let first = g[0].frame;
    let end = g.last().unwrap().frame + 1;
    let mut samples = Vec::with_capacity(end - first);
    let mut d = Decoder::new(c, first, false)?;
    for k in 0..g.len() - 1 {
        let (a, b) = (&g[k], &g[k + 1]);
        let scan = a.visible && b.visible && b.frame - a.frame <= (c.fps * 4.) as usize;
        let mut choices = Vec::new();
        if scan {
            if d.next + 120 < a.frame {
                d = Decoder::new(c, a.frame, false)?
            }
            for f in a.frame..=b.frame {
                d.advance(f)?;
                choices.push(candidates(c, &d, model, f, interpolate(&g, k, f)));
            }
        }
        let mut prev = Vec2::ZERO;
        for f in a.frame..b.frame {
            let p = interpolate(&g, k, f);
            let mut v = direction(p.x, p.y);
            let mut confidence = if a.visible && f == a.frame { 1. } else { 0. };
            if scan && f > a.frame {
                let t = (f - a.frame) as f32 / (b.frame - a.frame) as f32;
                let l = &choices[0][12].z;
                let r = &choices.last().unwrap()[12].z;
                let mut best = 0.36;
                let mut shift = Vec2::ZERO;
                for q in &choices[f - a.frame] {
                    let sim = (1. - t) * dot(l, &q.z) + t * dot(r, &q.z);
                    let score = sim
                        - (0.42 * q.delta.length() + 0.38 * q.delta.distance(prev))
                            / p.z.to_radians();
                    if score > best {
                        best = score;
                        confidence = sim;
                        shift = q.delta
                    }
                }
                prev = prev.lerp(shift, 0.55);
                let right = v.cross(Vec3::Z).normalize_or(Vec3::X);
                v = (v + right * prev.x + v.cross(right) * prev.y).normalize()
            }
            let [pan, tilt] = angles(v);
            samples.push([pan, tilt, p.z, confidence])
        }
    }
    let last = g.last().unwrap();
    samples.push([
        wrap(last.pan),
        last.tilt,
        last.height,
        if last.visible { 1. } else { 0. },
    ]);
    Ok(Track::world(first, samples, c.fps as f32))
}
