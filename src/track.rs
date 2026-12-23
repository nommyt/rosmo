//! Box tracking in a tangent plane on the sphere. Match the whole selection
//! and its quadrants at multiple scales. The frozen template limits drift
//! and a short-lived template tolerates appearance changes.
use crate::extensions::{Embedding, Model};
use crate::{
    edit::{Edit, wrap},
    media::{Clip, Decoder},
    video::Frame,
};
use anyhow::{Result, ensure};
use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Serialize, Deserialize)]
pub struct File {
    pub version: u8,
    pub source: String,
    pub frames: usize,
    pub track: Track,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FollowMode {
    #[default]
    Both,
    Pan,
    Tilt,
}
impl FollowMode {
    pub const ALL: [Self; 3] = [Self::Both, Self::Pan, Self::Tilt];
}
fn default_ease() -> f32 {
    0.32
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Track {
    // The available samples stay intact when the active interval is trimmed.
    pub first: usize,
    pub start: usize,
    pub end: usize,
    pub smooth: f32,
    #[serde(default)]
    pub mode: FollowMode,
    #[serde(default = "default_ease")]
    pub ease_seconds: f32,
    #[serde(default)]
    pub offset: [f32; 2],
    pub fps: f32,
    // Stabilizer yaw used to smooth subject angles in the world basis.
    bearing: Arc<Vec<f32>>,
    extent: [f32; 2],
    // pan and tilt in degrees, relative scale, and confidence
    pub samples: Arc<Vec<[f32; 4]>>,
}
impl Track {
    pub fn world(first: usize, samples: Vec<[f32; 4]>, fps: f32) -> Self {
        Self {
            first,
            start: first,
            end: first + samples.len(),
            fps,
            smooth: 80.,
            offset: [0.; 2],
            mode: FollowMode::Both,
            ease_seconds: default_ease(),
            bearing: Arc::new(vec![0.; samples.len()]),
            extent: [0.63f32.to_radians(), 1f32.to_radians()],
            samples: Arc::new(samples),
        }
    }
    pub fn estimated(&self, f: usize) -> bool {
        self.contains(f) && self.samples[f - self.first][3] == 0.
    }
    /// Contiguous low-confidence spans, clipped to the active follow range.
    pub fn gaps(&self, start: usize, end: usize) -> Vec<[usize; 2]> {
        let mut gaps = Vec::new();
        let end = end.min(self.end);
        let mut i = start.max(self.start);
        while i < end {
            if !self.estimated(i) {
                i += 1;
                continue;
            }
            let from = i;
            while i < end && self.estimated(i) {
                i += 1;
            }
            gaps.push([from, i]);
        }
        gaps
    }
    pub fn join(&self, other: &Self, c: &Clip, level: u8) -> Self {
        let (a, b) = if other.start < self.start {
            (other, self)
        } else {
            (self, other)
        };
        let first = a.start;
        let end = a.end.max(b.end);
        let sample = |track: &Self, f: usize| {
            let i = f - track.first;
            let [x, y, s, q] = track.samples[i];
            [
                wrap(x + track.bearing[i]),
                y,
                s * track.extent[1].to_degrees(),
                q,
            ]
        };
        let l = sample(a, a.end - 1);
        let r = sample(b, b.start);
        let mut points = Vec::new();
        for f in first..end {
            let v = if other.contains(f) {
                sample(other, f)
            } else if self.contains(f) {
                let from = if f < other.start {
                    other.start - f
                } else {
                    f + 1 - other.end
                };
                let mut point = sample(self, f);
                if self.estimated(f) && from < (c.fps * 1.5) as usize {
                    let near = sample(other, f.clamp(other.start, other.end - 1));
                    let t = (1. - from as f32 / (c.fps as f32 * 1.5)).powi(2);
                    point[0] = wrap(point[0] + wrap(near[0] - point[0]) * t);
                    point[1] += t * (near[1] - point[1]);
                }
                point
            } else {
                let t = (f - a.end + 1) as f32 / (b.start - a.end + 1) as f32;
                let t = t * t * (3. - 2. * t);
                [
                    wrap(l[0] + t * wrap(r[0] - l[0])),
                    l[1] + t * (r[1] - l[1]),
                    l[2] + t * (r[2] - l[2]),
                    0.,
                ]
            };
            points.push(v)
        }
        let mut out = Self::world(first, points, self.fps);
        out.smooth = self.smooth;
        out.mode = self.mode;
        out.ease_seconds = self.ease_seconds;
        out.offset = self.offset;
        out.extent[0] = out.extent[1] * self.extent[0] / self.extent[1];
        if matches!(level, 1 | 3) {
            out.rebase(&c.rig, 2, level)
        }
        out
    }
    pub fn limit(&self) -> usize {
        self.first + self.samples.len()
    }
    pub fn valid(&self, frames: usize) -> bool {
        self.first <= self.start
            && self.start < self.end
            && self.first <= frames
            && self.samples.len() <= frames - self.first
            && self.end <= self.limit()
            && (0.0..=100.).contains(&self.smooth)
            && (0.0..=5.).contains(&self.ease_seconds)
            && (1.0..=240.).contains(&self.fps)
            && self.bearing.len() == self.samples.len()
            && self.bearing.iter().all(|a| a.is_finite())
            && self.offset.iter().all(|x| x.is_finite())
            && self.extent.iter().all(|&v| v > 0. && v.is_finite())
            && self
                .samples
                .iter()
                .all(|s| s.iter().all(|x| x.is_finite()) && s[2] > 0.)
    }
    pub fn contains(&self, f: usize) -> bool {
        (self.start..self.end).contains(&f)
    }
    pub fn trim(&mut self, left: bool, f: usize) {
        if left {
            self.start = f.clamp(self.first, self.end - 1)
        } else {
            self.end = f.clamp(self.start + 1, self.limit())
        }
    }
    // Symmetric smoothing has no tracking delay. Average on the sphere to
    // cross ±180° without a spin. Keep roll and field of view user editable.
    pub fn center(&self, f: usize) -> [f32; 2] {
        let i = f - self.first;
        let [yaw, pitch, ..] = self.samples[i];
        let sigma = self.smooth * 0.003 * self.fps;
        if sigma < 0.25 {
            return [yaw, pitch];
        }
        let radius = (sigma * 3.).ceil() as usize;
        let mut sum = Vec3::ZERO;
        let mut trend = Vec3::ZERO;
        let (mut first, mut second) = (0., 0.);
        for j in i.saturating_sub(radius).max(self.start - self.first)
            ..=(i + radius).min(self.end - 1 - self.first)
        {
            let [a, b, _, quality] = self.samples[j];
            let weight =
                (-0.5 * (i.abs_diff(j) as f32 / sigma).powi(2)).exp() * quality.clamp(0.15, 1.);
            let point = direction(a + self.bearing[j] - self.bearing[i], b) * weight;
            let dt = j as f32 - i as f32;
            sum += point;
            trend += point * dt;
            first += weight * dt;
            second += weight * dt * dt;
        }
        // A truncated Gaussian anticipates motion on entry and lags on exit.
        // Blend toward a local linear fit at both ends for constant-speed pans.
        let margin = (f - self.start).min(self.end - 1 - f) as f32;
        if second > 1e-5 && margin < radius as f32 {
            let mix = 1. - margin / radius as f32;
            sum -= trend * (mix * first / second);
        }
        angles(sum.normalize_or(direction(yaw, pitch)))
    }
    // Keep the selected world direction when the stabilizer basis changes.
    pub fn rebase(&mut self, rig: &crate::djmd::Rig, old: u8, new: u8) {
        self.bearing = Arc::new(
            (self.first..self.limit())
                .map(|f| rig.bearing(f, new))
                .collect(),
        );
        for (i, s) in Arc::make_mut(&mut self.samples).iter_mut().enumerate() {
            let frame = self.first + i;
            let p = rig.pose(frame, new).inverse() * (rig.pose(frame, old) * direction(s[0], s[1]));
            s[..2].copy_from_slice(&angles(p));
        }
    }
    pub fn apply(&self, f: usize, in_out: (usize, usize), camera: &mut [f32; 4]) {
        let (a, b) = in_out;
        let [yaw, pitch] = self.center(f);
        // Ease back into manual framing at internal cuts. Leave the clip
        // boundaries fully tracked, even on the first and last frames.
        let ramp = (self.fps * self.ease_seconds)
            .min((self.end - self.start) as f32 / 3.)
            .max(1.);
        let mut t = 1f32;
        if self.start > a {
            t = t.min((f - self.start + 1) as f32 / ramp)
        }
        if self.end < b {
            t = t.min((self.end - f) as f32 / ramp)
        }
        let weight = t * t * (3. - 2. * t);
        if self.mode != FollowMode::Tilt {
            camera[0] = wrap(camera[0] + weight * wrap(yaw + self.offset[0] - camera[0]));
        }
        if self.mode != FollowMode::Pan {
            camera[1] += weight * ((pitch + self.offset[1]).clamp(-90., 90.) - camera[1]);
        }
    }
    /// Project into the editable camera. Use overlay_at with Edit::framed
    /// when the rendered view includes automatic banking.
    pub fn overlay(&self, e: &Edit, f: usize) -> Option<[f32; 4]> {
        self.overlay_at(e, f, e.effected(f, e.at(f)))
    }
    pub fn overlay_at(&self, e: &Edit, f: usize, cam: [f32; 4]) -> Option<[f32; 4]> {
        if !self.contains(f) {
            return None;
        }
        let [x, y, s, ..] = self.samples[f - self.first];
        let p = orientation(cam).inverse() * direction(x, y);
        if self.samples[f - self.first][3] == 0. {
            return None;
        }
        if e.format == 3 {
            let [a, b] = angles(p);
            let center = Vec2::new(0.5 + a / 360., 0.5 - b / 180.);
            let half = Vec2::from_array(self.extent) * s * 0.5
                / Vec2::new(
                    std::f32::consts::TAU * b.to_radians().cos().max(0.1),
                    std::f32::consts::PI,
                );
            return Some(rect(center - half, center + half));
        }
        let lens = e.lens(f);
        let denom = p.y + lens.curvature;
        if denom <= 0.001 {
            return None;
        }
        let scale = viewport(e, lens, cam);
        let plane = Vec2::new(p.x, -p.z) / (denom * scale);
        let scale = scale * inverse_scale(lens, plane);
        let center = Vec2::splat(0.5) + Vec2::new(p.x, -p.z) / (denom * scale);
        let half = Vec2::from_array(self.extent) * s * 0.5 / (scale * denom);
        Some(rect(center - half, center + half))
    }
}

pub fn rect(a: Vec2, b: Vec2) -> [f32; 4] {
    let lo = a.min(b).clamp(Vec2::ZERO, Vec2::ONE);
    let hi = a.max(b).clamp(Vec2::ZERO, Vec2::ONE);
    [lo.x, lo.y, hi.x, hi.y]
}
// Recover normalized screen position from the distorted lens plane.
// The bounded cross term is contractive throughout the visible rectangle.
fn inverse_scale(e: crate::edit::Lens, plane: Vec2) -> Vec2 {
    let mut scale = Vec2::ONE;
    if e.action != 0. {
        for _ in 0..8 {
            let screen = 2. * plane / scale;
            scale = e.lens_scale(screen.x, screen.y);
        }
    }
    scale
}
#[test]
fn action_lens_round_trip() {
    let mut e = Edit::new(24);
    e.smooth_pov();
    assert_eq!(e.base_lens().lens_scale(0., 0.), Vec2::ONE);
    e.action_lens = true;
    for curvature in [0., 0.25, 0.9, 1.] {
        e.curvature = curvature;
        for i in -20..=20 {
            let x = i as f32 / 20.;
            let mut last = -2.;
            for j in -20..=20 {
                let y = j as f32 / 20.;
                let scale = e.base_lens().lens_scale(x, y);
                let plane = Vec2::new(x, y) * scale;
                assert!(plane.y > last);
                last = plane.y;
                assert!(inverse_scale(e.base_lens(), plane * 0.5).abs_diff_eq(scale, 1e-5));
            }
        }
    }
    for format in 1..=3 {
        e.format = format;
        assert_eq!(e.base_lens().lens_scale(0.8, 0.9), Vec2::ONE);
    }
}
fn viewport(e: &Edit, lens: crate::edit::Lens, cam: [f32; 4]) -> Vec2 {
    let (w, h) = e.dimensions(true);
    Vec2::new(1., h as f32 / w as f32) * (2. * lens.radius(cam[3]))
}
pub fn orientation(cam: [f32; 4]) -> Quat {
    let [a, b, r, _] = cam.map(f32::to_radians);
    Quat::from_rotation_z(-a) * Quat::from_rotation_x(b) * Quat::from_rotation_y(r)
}
pub(crate) fn direction(a: f32, b: f32) -> Vec3 {
    let (x, y) = a.to_radians().sin_cos();
    let (z, t) = b.to_radians().sin_cos();
    Vec3::new(x * t, y * t, z)
}
pub(crate) fn angles(p: Vec3) -> [f32; 2] {
    [
        p.x.atan2(p.y).to_degrees(),
        p.z.clamp(-1., 1.).asin().to_degrees(),
    ]
}

const SIDE: usize = 17;
const MID: usize = SIDE / 2;
const PIXELS: usize = SIDE * SIDE;
type Patch = [Vec3; PIXELS];

// Color channels are luminance and two opponent colors. Subtracting
// patch means in the luminance term tolerates exposure changes.
fn correlate(a: &Patch, b: &Patch) -> f32 {
    let mut sums = [[0f32; 6]; 4];
    let mut color = 0.;
    for i in 0..PIXELS {
        let (x, y) = (a[i], b[i]);
        let q = &mut sums[usize::from(i % SIDE > MID) + 2 * usize::from(i / SIDE > MID)];
        // Peripheral pixels often contain background moving in the opposite direction.
        let edge = (i % SIDE).abs_diff(MID).max((i / SIDE).abs_diff(MID));
        let w = if edge >= 7 { 0.3 } else { 1. };
        q[0] += w * x.x;
        q[1] += w * y.x;
        q[2] += w * x.x * x.x;
        q[3] += w * y.x * y.x;
        q[4] += w * x.x * y.x;
        q[5] += w;
        color += w * ((x.y - y.y).abs() + (x.z - y.z).abs()).min(0.5);
    }
    let ncc = |[x, y, xx, yy, xy, n]: [f32; 6]| {
        let var = ((xx - x * x / n).max(0.) * (yy - y * y / n).max(0.)).sqrt();
        ((xy - x * y / n) / (var + 0.006)).clamp(-1., 1.)
    };
    let mut all = [0.; 6];
    let mut local = 0.;
    for q in sums {
        for k in 0..6 {
            all[k] += q[k]
        }
        local += ncc(q);
    }
    ncc(all) * 0.76 + 0.06 * local - 1.15 * color / all[5]
}
// Complement spatial matching with an order-independent check when the
// subject rotates. An unrelated high-contrast edge is a poor color match.
fn appearance(p: &Patch) -> [f32; 125] {
    let mut h = [0.; 125];
    for v in p {
        let bin = |c: f32| ((c * 5.) as usize).min(4);
        h[bin(v.x) + 5 * bin(0.5 + v.y * 2.) + 25 * bin(0.5 + v.z * 2.)] += 1.;
    }
    h.map(|v| (v / PIXELS as f32).sqrt())
}
// Remove row means for narrow subjects so a line of trees or a horizon
// cannot dominate the similarity score when a person leaves the box.
fn silhouette(a: &Patch, b: &Patch) -> f32 {
    let mut xx = 0.;
    let mut xy = 0.;
    let mut yy = 0.;
    for y in 0..SIDE {
        let mut u = 0.;
        let mut v = 0.;
        for x in 0..SIDE {
            let i = y * SIDE + x;
            let (l, r) = (a[i].x, b[i].x);
            xx += l * l;
            xy += l * r;
            yy += r * r;
            u += l;
            v += r;
        }
        xx -= u * u / SIDE as f32;
        xy -= u * v / SIDE as f32;
        yy -= v * v / SIDE as f32;
    }
    xy / ((xx.max(0.) * yy.max(0.)).sqrt() + 0.015)
}
pub(crate) struct Grid {
    data: Vec<Vec3>,
    width: usize,
}
impl Grid {
    pub(crate) fn sample(
        frame: &Frame,
        c: &Clip,
        pose: Quat,
        center: Vec3,
        step: Vec2,
        radius: usize,
    ) -> Self {
        let width = SIDE + 2 * radius;
        let right = center.cross(Vec3::Z).normalize_or(Vec3::X);
        let down = center.cross(right);
        let mut data = Vec::with_capacity(width * width);
        for y in 0..width {
            let base = pose * (center + down * step.y * (y as f32 - (width / 2) as f32));
            let dx = pose * right * step.x;
            for x in 0..width {
                let ray = (base + dx * (x as f32 - (width / 2) as f32)).normalize();
                let rgb = if c.rig.projection != 0. {
                    frame.projected::<false>(ray, c.rig.projection)
                } else {
                    let j = usize::from(ray.y > 0.);
                    let lens = &c.rig.lenses[j];
                    let (uv, _) = lens.project(lens.rotation * ray);
                    frame.sample::<false>(uv, j)
                };
                data.push(Vec3::new(
                    rgb.dot(Vec3::new(0.213, 0.715, 0.072)),
                    rgb.x - rgb.y,
                    rgb.z - rgb.y,
                ));
            }
        }
        Self { data, width }
    }
    pub(crate) fn patch(&self, x: usize, y: usize) -> Patch {
        std::array::from_fn(|k| self.data[(y + k / SIDE) * self.width + x + k % SIDE])
    }
}
#[derive(Clone)]
struct Tracker {
    ai: Option<(Arc<Model>, Embedding, Embedding)>,
    seed: Patch,
    recent: Patch,
    pos: Vec3,
    velocity: Vec2,
    step: Vec2,
    scale: f32,
    lost: usize,
}
fn similarity(a: &Embedding, b: &Embedding) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
struct Match {
    evidence: f32,
    score: f32,
    delta: Vec2,
    scale: f32,
    patch: Patch,
}
impl Tracker {
    fn search(&self, grid: &Grid, scale: f32, r: usize) -> Match {
        let n = r * 2 + 1;
        let mut scores = vec![0.; n * n];
        let mut best = 0;
        for y in 0..n {
            for x in 0..n {
                let patch = grid.patch(x, y);
                let (dx, dy) = (x.abs_diff(r), y.abs_diff(r));
                let prior = if self.lost > 0 { 0.00055 } else { 0.002 };
                let score = 0.67 * correlate(&patch, &self.recent)
                    + 0.33 * correlate(&patch, &self.seed)
                    - prior * (dx * dx + dy * dy) as f32;
                let score = if self.step.y > self.step.x * 1.36 {
                    0.50 * score
                        + 0.38 * silhouette(&patch, &self.recent)
                        + 0.12 * silhouette(&patch, &self.seed)
                        - 0.002 * (dx * dx + dy * dy) as f32
                } else {
                    score
                };
                scores[y * n + x] = score;
                if score > scores[best] {
                    best = y * n + x
                }
            }
        }
        // Rerank distinct local peaks. Keep spatial refinement on the dense
        // photometric surface, where the two neighboring samples are available.
        let mut evidence = 0.;
        let mut rank = f32::NEG_INFINITY;
        if let Some((model, seed, last)) = &self.ai {
            let mut peaks = scores.clone();
            let strongest = scores[best];
            for _ in 0..if self.lost == 0 { 3 } else { 7 } {
                let k = (0..peaks.len())
                    .max_by(|&a, &b| peaks[a].total_cmp(&peaks[b]))
                    .unwrap();
                if peaks[k] < strongest - 0.32 {
                    break;
                }
                let (x, y) = (k % n, k / n);
                let z = model.encode(&grid.patch(x, y));
                let response = 0.55 * similarity(seed, &z) + 0.45 * similarity(last, &z);
                let candidate = scores[k] + 0.26 * response;
                if candidate > rank {
                    best = k;
                    rank = candidate;
                    evidence = response
                }
                for j in y.saturating_sub(2)..=(y + 2).min(n - 1) {
                    peaks[j * n + x.saturating_sub(2)..=j * n + (x + 2).min(n - 1)]
                        .fill(f32::NEG_INFINITY)
                }
            }
        }
        let (x, y) = (best % n, best / n);
        let refine = |i: usize, offset: usize| {
            if i == 0 || i + 1 == n {
                return 0.;
            }
            let (a, b, c) = (scores[best - offset], scores[best], scores[best + offset]);
            ((c - a) * 0.5 / (2. * b - a - c).max(1e-6)).clamp(-0.5, 0.5)
        };
        let delta =
            Vec2::new(x as f32 + refine(x, 1), y as f32 + refine(y, n)) - Vec2::splat(r as f32);
        Match {
            evidence,
            score: scores[best],
            delta,
            scale,
            patch: grid.patch(x, y),
        }
    }
    fn advance(&mut self, frame: &Frame, c: &Clip, pose: Quat) -> Option<[f32; 4]> {
        let right = self.pos.cross(Vec3::Z).normalize_or(Vec3::X);
        let down = self.pos.cross(right);
        let predict = (self.pos + right * self.velocity.x + down * self.velocity.y).normalize();
        let radius = if self.lost == 0 {
            5
        } else {
            (6 + self.lost).min(13)
        };
        let find = |scale| {
            self.search(
                &Grid::sample(frame, c, pose, predict, self.step * scale, radius),
                scale,
                radius,
            )
        };
        let mut best = find(self.scale);
        if best.score < 0.86 {
            let (small, big) = rayon::join(
                || find((self.scale * 0.91).clamp(0.45, 2.5)),
                || find((self.scale * 1.1).clamp(0.45, 2.5)),
            );
            for alt in [small, big] {
                if alt.score > best.score + 0.022 {
                    best = alt
                }
            }
        }
        let similarity = correlate(&best.patch, &self.seed);
        let color_match = appearance(&self.seed)
            .iter()
            .zip(appearance(&best.patch))
            .map(|(a, b)| a * b)
            .sum::<f32>();
        let consistent = similarity >= 0.2 || (color_match > 0.78 && similarity > 0.045);
        let tall = self.step.y > self.step.x * 1.36;
        let mismatch = tall
            && (silhouette(&best.patch, &self.seed) < 0.08
                || silhouette(&best.patch, &self.recent) < 0.19);
        let passed = if tall {
            best.score >= 0.38 && (consistent || similarity > 0.08) && !mismatch
        } else {
            best.score >= 0.42 && consistent
        };
        let passed = if self.ai.is_some() {
            let strong = best.evidence > 0.66 && best.score > 0.30 && !mismatch;
            (strong || passed) && (self.lost < 4 || best.evidence > 0.38)
        } else {
            passed
        };
        if !passed || color_match < 0.52 {
            self.lost += 1;
            if self.lost <= 15 {
                self.pos = predict
            }
            self.velocity *= 0.97;
            return None;
        }
        let delta = best.delta * self.step * best.scale;
        self.pos = (predict + right * delta.x + down * delta.y).normalize();
        self.velocity =
            (self.velocity + (0.48 / (1. + self.lost as f32)) * delta).clamp_length_max(0.16);
        self.lost = 0;
        self.scale = best.scale;
        if let Some((model, _, last)) = &mut self.ai
            && best.evidence > 0.62
            && best.score > 0.55
        {
            *last = model.encode(&best.patch);
        }
        if best.score > 0.49 {
            for i in 0..PIXELS {
                self.recent[i] = self.recent[i] * 0.75 + best.patch[i] * 0.23 + self.seed[i] * 0.02;
            }
        }
        let [a, b] = angles(self.pos);
        Some([a, b, self.scale, best.score])
    }
}

pub fn follow(
    c: &Clip,
    e: &Edit,
    seed: usize,
    selection: [f32; 4],
    model: Option<Arc<Model>>,
    mut keep: impl FnMut(usize) -> bool,
) -> Result<Track> {
    let [x, y, u, v] = selection;

    ensure!(
        (e.start..e.end).contains(&seed),
        "Select a frame inside the clip trim"
    );
    ensure!(
        selection.iter().all(|a| (0.0..=1.).contains(a)) && u - x >= 0.003 && v - y >= 0.005,
        "Drag a larger box around the subject"
    );
    let cam = e.framed(&c.rig, seed);
    let lens = e.lens(seed);
    let size = viewport(e, lens, cam);
    let size = size * lens.lens_scale(x + u - 1., y + v - 1.);
    let center = Vec2::new((x + u - 1.) / 2., (y + v - 1.) / 2.) * size;
    let (view, extent) = if e.format == 3 {
        let lat = (1. - y - v) * 90.;
        (
            direction((x + u - 1.) * 180., lat),
            Vec2::new(
                (u - x) * std::f32::consts::TAU * lat.to_radians().cos(),
                (v - y) * std::f32::consts::PI,
            ),
        )
    } else {
        let ray = lens.ray(center.x, -center.y);
        (
            ray,
            size * Vec2::new(u - x, v - y) * (ray.normalize().y + lens.curvature),
        )
    };
    // Inertial coordinates decouple subject motion from camera pans.
    let basis = if matches!(e.level, 1 | 3) { 2 } else { e.level };
    let pos = Quat::from_rotation_z(-c.rig.bearing(seed, e.level).to_radians())
        * orientation(cam)
        * view.normalize();
    let extent = extent.clamp(Vec2::splat(0.025), Vec2::splat(1.5));
    let step = extent / (SIDE - 1) as f32;
    let mut decoder = Decoder::new(c, seed, false)?;
    decoder.advance(seed)?;
    let patch = Grid::sample(&decoder.frame, c, c.rig.pose(seed, basis), pos, step, 0).patch(0, 0);
    ensure!(
        correlate(&patch, &patch) > 0.55,
        "Select a box with more texture"
    );
    let assisted = model.is_some();
    let initial = Tracker {
        ai: model.map(|m| {
            let z = m.encode(&patch);
            (m, z, z)
        }),
        seed: patch,
        recent: patch,
        pos,
        velocity: Vec2::ZERO,
        step,
        scale: 1.,
        lost: 0,
    };
    let [a, b] = angles(pos);
    let mut points = vec![[0.; 4]; e.end - e.start];
    points[seed - e.start] = [a, b, 1., 1.];
    let mut done = 0;
    let mut run =
        |model: &mut Tracker, f: usize, frame: &Frame, last: &mut usize| -> Result<bool> {
            done += 1;
            ensure!(keep(done), "Tracking canceled");
            if let Some(hit) = model.advance(frame, c, c.rig.pose(f, basis)) {
                let old = points[*last - e.start];
                for k in 1..f.abs_diff(*last) {
                    let t = k as f32 / f.abs_diff(*last) as f32;
                    let j = if f > *last { *last + k } else { *last - k };
                    points[j - e.start] = [
                        wrap(old[0] + t * wrap(hit[0] - old[0])),
                        old[1] + t * (hit[1] - old[1]),
                        old[2] + t * (hit[2] - old[2]),
                        0.,
                    ];
                }
                points[f - e.start] = hit;
                *last = f;
            }
            // Isolated weak matches during occlusion must not reset the
            // loss timer indefinitely. Check actual evidence, excluding
            // positions filled in by interpolation, in either direction.
            let window = (c.fps * if assisted { 1.7 } else { 0.7 }).ceil() as usize;
            if f.abs_diff(seed) >= window {
                let i = f - e.start;
                let recent = if f > seed {
                    &points[i + 1 - window..=i]
                } else {
                    &points[i..i + window]
                };
                if recent.iter().map(|s| s[3]).sum::<f32>()
                    < window as f32 * if assisted { 0.125 } else { 0.23 }
                {
                    if let Some((n, _)) = recent
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s[3] >= 0.5)
                        .min_by_key(|(n, _)| if f > seed { window - n - 1 } else { *n })
                    {
                        *last = if f > seed { f + 1 - window + n } else { f + n }
                    }
                    return Ok(false);
                }
            }
            Ok(model.lost < (c.fps * if assisted { 1.5 } else { 0.65 }).ceil() as usize)
        };
    let mut forward = initial.clone();
    let mut last = seed;
    for f in seed + 1..e.end {
        decoder.advance(f)?;
        if !run(&mut forward, f, &decoder.frame, &mut last)? {
            break;
        }
    }
    drop(decoder);
    // Decode short forward batches for the reverse pass. No clip-sized
    // frame cache, even on long OSVs.
    let mut reverse = initial;
    let mut first = seed;
    let mut end = seed;
    'back: while end > e.start {
        let begin = end.saturating_sub(16).max(e.start);
        let mut decoder = Decoder::new(c, begin, false)?;
        let mut batch = Vec::new();
        for f in begin..end {
            decoder.advance(f)?;
            batch.push(decoder.frame.clone());
        }
        for (f, image) in (begin..end).zip(batch).rev() {
            if !run(&mut reverse, f, &image, &mut first)? {
                break 'back;
            }
        }
        end = begin;
    }
    ensure!(
        first < last,
        "Subject lost. Select a tighter box with distinctive detail."
    );
    ensure!(keep(done + 1), "Tracking canceled");
    points.truncate(last + 1 - e.start);
    points.drain(..first - e.start);
    let bearing: Vec<_> = (first..=last).map(|f| c.rig.bearing(f, e.level)).collect();
    for (sample, b) in points.iter_mut().zip(&bearing) {
        sample[0] = wrap(sample[0] - b)
    }
    Ok(Track {
        bearing: Arc::new(bearing),
        first,
        start: first,
        end: last + 1,
        fps: c.fps as f32,
        smooth: 65.,
        offset: [0.; 2],
        mode: FollowMode::Both,
        ease_seconds: default_ease(),
        extent: extent.to_array(),
        samples: Arc::new(points),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Track {
        Track {
            first: 10,
            bearing: Arc::new(vec![0.; 100]),
            start: 10,
            end: 110,
            smooth: 65.,
            fps: 30.,
            offset: [0.; 2],
            mode: FollowMode::Both,
            ease_seconds: default_ease(),
            extent: [0.3, 0.4],
            samples: Arc::new(
                (0..100)
                    .map(|i| [if i % 2 == 0 { 179. } else { -179. }, 0., 1., 1.])
                    .collect(),
            ),
        }
    }
    #[test]
    fn smooth_across_longitude_wrap() {
        let mut t = example();
        assert!(t.center(45)[0].abs() > 179.95);
        t.smooth = 0.;
        assert_eq!(t.center(45), [-179., 0.]);
    }
    #[test]
    fn trim_preserves_samples_and_manual_camera() {
        let mut e = Edit::new(130);
        e.camera = [30., 0., 0., 90.];
        let mut t = example();
        t.trim(true, 25);
        t.trim(false, 70);
        e.tracking = Some(t);
        assert_eq!(e.at(24), e.camera);
        assert_eq!(e.at(70), e.camera);
        assert!(e.at(45)[0].abs() > 179.);
        assert!(wrap(e.at(25)[0] - e.camera[0]).abs() < 6.);
        let mut cam = e.at(45);
        cam[0] = wrap(cam[0] + 7.);
        e.set_camera(45, cam, false);
        assert!(wrap(e.at(45)[0] - cam[0]).abs() < 0.01);
        assert!(e.keys.is_empty());
        let mut e: Edit = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        let t = e.tracking.as_mut().unwrap();
        t.trim(true, 0);
        t.trim(false, 130);
        assert_eq!((t.start, t.end), (10, 110));
        e.validate(130).unwrap();
        e.bake_track();
        assert!(e.tracking.is_none());
        assert_eq!(e.keys.first().unwrap().0, 10);
        assert_eq!(e.keys.last().unwrap().0, 109);
    }
    #[test]
    fn camera_spin_does_not_drag_subject() {
        let mut t = example();
        let path: Vec<_> = (0..100).map(|i| 180. * (i as f32 * 0.23).sin()).collect();
        t.samples = Arc::new(path.iter().map(|&p| [wrap(50. - p), 0., 1., 1.]).collect());
        t.bearing = Arc::new(path);
        for f in t.start..t.end {
            assert!(wrap(t.center(f)[0] + t.bearing[f - t.start] - 50.).abs() < 0.001)
        }
    }
    #[test]
    fn reversed_selection_and_invalid_track() {
        assert_eq!(rect(Vec2::ONE, Vec2::splat(-0.1)), [0., 0., 1., 1.]);
        let mut t = example();
        t.end = 120;
        assert!(!t.valid(130));
        t.first = usize::MAX;
        assert!(!t.valid(130));
    }
    #[test]
    #[ignore = "Set ROSMO_TEST_CLIP to the 0055 chairlift recording"]
    fn track_lift() -> Result<()> {
        let c = Clip::load(std::path::Path::new(
            &std::env::var_os("ROSMO_TEST_CLIP").unwrap(),
        ))?;
        let a = Track::world(0, vec![[179., 3., 5., 1.]; 20], c.fps as f32);
        let b = Track::world(40, vec![[-179., 7., 4., 1.]; 20], c.fps as f32);
        let joined = a.join(&b, &c, 2);
        assert!(joined.estimated(29) && joined.center(29)[0].abs() > 178.);
        assert!(joined.valid(c.frames) && joined.limit() == 60);
        let mut e = Edit::new(c.frames);
        e.camera = [-122., 0., 0., 100.];
        assert!(follow(&c, &e, 0, [0.37, 0.29, 0.61, 0.72], None, |_| false).is_err());
        let t = follow(&c, &e, 0, [0.37, 0.29, 0.61, 0.72], None, |_| true)?;
        assert_eq!((t.first, t.end), (0, c.frames));
        assert!(
            t.samples
                .iter()
                .all(|p| (-135.0..=-85.).contains(&p[0]) && p[1].abs() < 22.)
        );
        let acceleration = |v: &[[f32; 2]]| {
            v.windows(3)
                .map(|p| {
                    let d = Vec2::from_array(p[2]) - 2. * Vec2::from_array(p[1])
                        + Vec2::from_array(p[0]);
                    d.length_squared()
                })
                .sum::<f32>()
                .sqrt()
                / ((v.len() - 2) as f32).sqrt()
        };
        let raw = acceleration(&t.samples.iter().map(|s| [s[0], s[1]]).collect::<Vec<_>>());
        let smooth = acceleration(&(0..c.frames).map(|f| t.center(f)).collect::<Vec<_>>());
        println!("Camera acceleration RMS {raw:.4} → {smooth:.4} degrees/frame²");
        assert!(smooth < raw * 0.5);
        e.start = 157;
        e.end = 297;
        let t = follow(&c, &e, 216, [0.54, 0.44, 0.73, 0.795], None, |_| true)?;
        assert_eq!((t.first, t.end), (157, 297));
        Ok(())
    }
}

#[test]
fn stabilized_panorama_keeps_horizon() {
    let mut e = Edit::new(40);
    e.format = 3;
    e.tracking = Some(Track::world(
        0,
        (0..40)
            .map(|i| [wrap(178. + i as f32 * 0.1), -19., 8., 1.])
            .collect(),
        30.,
    ));
    for f in 1..40 {
        let v = e.at(f);
        assert!(wrap(v[0] - e.at(f - 1)[0]).abs() < 0.2);
        assert_eq!(&v[1..3], &[0., 0.]);
        let [l, top, r, b] = e
            .tracking
            .as_ref()
            .unwrap()
            .overlay_at(&e, f, e.at(f))
            .unwrap();
        assert!(((l + r) * 0.5 - 0.5).abs() < 0.001 && top > 0.5 && b < 1.);
    }
}
