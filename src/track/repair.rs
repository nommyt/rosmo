//! Source-clock edits to one subject path. The selection is always resolved
//! against the actual frame the editor displayed, including bank and effects.
use super::*;
use anyhow::Context;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Replace,
    Add(usize, usize),
    Recover,
    Pin(usize),
    Retrack(usize),
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Replace => "Track subject",
            Self::Add(..) => "Add subject",
            Self::Recover => "Reacquire subject",
            Self::Pin(_) => "Correct position",
            Self::Retrack(_) => "Retrack section",
        }
    }

    pub fn range(self, e: &Edit, trim: Range<usize>, seed: usize) -> Result<Range<usize>> {
        ensure!(trim.contains(&seed), "Choose a frame inside the shot");
        if let Self::Add(start, end) = self {
            let free = e.vacant(seed, trim).context("Choose an untracked frame")?;
            ensure!(
                start >= free.start
                    && end <= free.end
                    && (start..end).contains(&seed)
                    && end - start >= 2,
                "Choose at least two free frames including the seed"
            );
            return Ok(start..end);
        }
        if self == Self::Replace {
            if e.more_tracks.is_empty() {
                return Ok(trim);
            }
            let t = e
                .subject_at(seed)
                .context("Choose a subject section or add a subject")?;
            return Ok(trim.start.max(t.start)..trim.end.min(t.end));
        }
        let t = e.nearby(seed).context("Track a subject first")?;
        match self {
            // A free interval can be bounded by a different subject on
            // either side. Never analyze through that subject on extension.
            Self::Recover if !t.contains(seed) => {
                e.vacant(seed, trim).context("No open tracking interval")
            }
            Self::Recover => {
                ensure!(
                    t.estimated(seed),
                    "Select an estimate or choose Retrack section"
                );
                let mut range = seed..seed + 1;
                while range.start > trim.start && t.estimated(range.start - 1) {
                    range.start -= 1;
                }
                while range.end < trim.end && t.estimated(range.end) {
                    range.end += 1;
                }
                Ok(range)
            }
            Self::Retrack(radius) | Self::Pin(radius) => {
                ensure!(
                    t.contains(seed),
                    "Select a tracked frame or reacquire first"
                );
                ensure!(
                    radius > 0 && radius <= (t.fps * 30.).ceil() as usize,
                    "Use a radius of one frame to 30 seconds"
                );
                let range = trim.start.max(t.start).max(seed.saturating_sub(radius))
                    ..trim.end.min(t.end).min(seed.saturating_add(radius + 1));
                ensure!(
                    !matches!(self, Self::Retrack(_)) || range.len() >= 2,
                    "Use Correct position on a single frame"
                );
                Ok(range)
            }
            Self::Replace | Self::Add(..) => unreachable!(),
        }
    }

    pub fn run(
        self,
        clip: &Clip,
        e: &Edit,
        trim: Range<usize>,
        seed: usize,
        selection: Selection,
        mut keep: impl FnMut(usize) -> bool,
    ) -> Result<Track> {
        let range = self.range(e, trim, seed)?;
        ensure!(range.end <= clip.frames, "Analysis outside recording");
        ensure!(keep(0), "Tracking canceled");
        let Selection {
            bounds,
            model,
            search,
        } = selection;
        let mut view = e.clone();
        if let Some(cam) = search {
            scout(&mut view, cam)?;
        }
        if matches!(self, Self::Pin(_)) || self == Self::Recover && range.len() == 1 {
            let (pos, extent) = target(clip, &view, seed, bounds)?;
            let old = e.nearby(seed).unwrap();
            let out = if let Self::Pin(radius) = self {
                old.pin(range, seed, radius, pos, extent.y)
            } else {
                let [yaw, pitch] = angles(pos);
                let bearing = clip.rig.bearing(seed, e.level);
                let mut point = Track::world(
                    seed,
                    vec![[wrap(yaw - bearing), pitch, extent.y.to_degrees(), 1.]],
                    old.fps,
                );
                point.bearing = Arc::new(vec![bearing]);
                old.join(&point, clip, e.level)
            };
            ensure!(keep(1), "Tracking canceled");
            return Ok(out);
        }
        // Changing the trim can change a follow ramp. Freeze the already
        // resolved base camera before narrowing the decoder's analysis window.
        view.camera = view.with_bank(&clip.rig, seed, view.at(seed));
        view.bank = 0.;
        view.clear_keys();
        view.clear_subjects();
        view.start = range.start;
        view.end = range.end;
        let found = follow(clip, &view, seed, bounds, model, keep)?;
        let result = match self {
            Self::Replace | Self::Add(..) => found,
            Self::Recover => {
                let mut path = e.nearby(seed).unwrap().join(&found, clip, e.level);
                path.bridge(&found, range);
                path
            }
            Self::Retrack(_) => e.nearby(seed).unwrap().patch(&found, seed),
            Self::Pin(_) => unreachable!(),
        };
        ensure!(result.valid(clip.frames), "Invalid tracking result");
        Ok(result)
    }
}

/// Build a temporary, level view to find a subject outside the current crop.
/// This must be applied to a disposable copy in the output aspect ratio.
pub fn scout(e: &mut Edit, [pan, tilt, fov]: [f32; 3]) -> Result<()> {
    ensure!(e.format != 3, "Choose a reframed view to search");
    ensure!(
        (-180.0..=180.).contains(&pan)
            && (-90.0..=90.).contains(&tilt)
            && (15.0..=175.).contains(&fov),
        "Search view requires pan ±180°, tilt ±90° and horizontal FOV 15–175°"
    );
    e.camera = [pan, tilt, 0., fov];
    e.clear_keys();
    e.effects.clear();
    e.clear_subjects();
    e.bank = 0.;
    e.action_lens = false;
    e.curvature = 1.;
    Ok(())
}

pub struct Selection {
    pub search: Option<[f32; 3]>,
    pub bounds: [f32; 4],
    pub model: Option<Arc<Model>>,
}

fn ease(v: f32) -> f32 {
    let t = v.clamp(0., 1.);
    t * t * (3. - 2. * t)
}
impl Track {
    /// Interpolate only between two confirmed observations. The camera may
    /// have turned underneath the subject, so interpolate inertial rays.
    pub fn occlusion(&mut self, left: usize, right: usize) -> Result<()> {
        ensure!(
            self.contains(left) && self.contains(right) && right.saturating_sub(left) > 1,
            "Choose two tracked frames with a gap between them"
        );
        ensure!(
            !self.estimated(left) && !self.estimated(right),
            "Select a visible subject at both ends"
        );
        let [a, b, h, _] = self.world_sample(left);
        let [x, y, k, _] = self.world_sample(right);
        let start = direction(a, b);
        let rotation = Quat::from_rotation_arc(start, direction(x, y));
        let points = Arc::make_mut(&mut self.samples);
        for f in left + 1..right {
            let t = ease((f - left) as f32 / (right - left) as f32);
            let [pan, tilt] = angles(Quat::IDENTITY.slerp(rotation, t) * start);
            let i = f - self.first;
            points[i] = [
                wrap(pan - self.bearing[i]),
                tilt,
                (h + t * (k - h)) / self.extent[1],
                0.,
            ];
        }
        Ok(())
    }

    fn world_sample(&self, f: usize) -> [f32; 4] {
        let i = f - self.first;
        let [yaw, pitch, s, q] = self.samples[i];
        [wrap(yaw + self.bearing[i]), pitch, s * self.extent[1], q]
    }
    // Apply a local spherical rotation rather than subtracting yaw across
    // the longitude wrap or tilting through the pole. Keep the old motion
    // underneath and mark only the hand-selected frame as observed.
    fn pin(&self, range: Range<usize>, seed: usize, radius: usize, pos: Vec3, height: f32) -> Self {
        let [x, y, h, _] = self.world_sample(seed);
        let delta = Quat::from_rotation_arc(direction(x, y), pos.normalize());
        let mut out = self.clone();
        let samples = Arc::make_mut(&mut out.samples);
        for f in range {
            let t = ease(1. - f.abs_diff(seed) as f32 / (radius + 1) as f32);
            let i = f - self.first;
            let [a, b, _, _] = self.world_sample(f);
            let p = Quat::IDENTITY.slerp(delta, t) * direction(a, b);
            let [yaw, pitch] = angles(p);
            let s = &mut samples[i];
            s[0] = wrap(yaw - self.bearing[i]);
            s[1] = pitch;
            s[2] *= 1. + t * (height / h - 1.);
            if f == seed {
                s[3] = 1.;
            }
        }
        out
    }
    // Blend the first and last few observed samples of a local retrack
    // into the original path. Never overwrite a known frame with a guess.
    fn patch(&self, found: &Self, seed: usize) -> Self {
        let mut out = self.clone();
        let samples = Arc::make_mut(&mut out.samples);
        let feather = (self.fps * 0.18).round().max(1.) as usize;
        for f in found.start..found.end {
            let i = f - self.first;
            let s = &mut samples[i];
            let [yaw, pitch, height, q] = found.world_sample(f);
            if q == 0. && s[3] > 0. {
                continue;
            }
            let weight = if f == seed || self.estimated(f) {
                1.
            } else if f < seed {
                ease((f - found.start + 1) as f32 / feather.min(seed - found.start + 1) as f32)
            } else {
                ease((found.end - f) as f32 / feather.min(found.end - seed) as f32)
            };
            s[0] = wrap(s[0] + weight * wrap(yaw - self.bearing[i] - s[0]));
            s[1] += weight * (pitch - s[1]);
            s[2] += weight * (height / self.extent[1] - s[2]);
            s[3] = q;
        }
        out
    }

    // A new match can be far from the original interpolated path. Taper its
    // direction into adjacent estimates, stopping at a measured point, shot
    // boundary or one second. Do not claim any new detections in this tail.
    fn bridge(&mut self, found: &Self, range: Range<usize>) {
        for (boundary, forward) in [(found.start, false), (found.end - 1, true)] {
            let mut len = 0;
            let limit = if forward {
                range.end - 1 - boundary
            } else {
                boundary - range.start
            };
            let frame = |d| if forward { boundary + d } else { boundary - d };
            for n in 1..=limit.min(self.fps.round() as usize) {
                if !self.estimated(frame(n)) {
                    break;
                }
                len = n;
            }
            if len == 0 {
                continue;
            }
            let [x, y, h, _] = self.world_sample(boundary);
            let [a, b, _, _] = self.world_sample(frame(1));
            let delta = Quat::from_rotation_arc(direction(a, b), direction(x, y));
            for n in 1..=len {
                let f = frame(n);
                let w = ease(1. - n as f32 / (len + 1) as f32);
                let [a, b, _, _] = self.world_sample(f);
                let [yaw, pitch] = angles(Quat::IDENTITY.slerp(delta, w) * direction(a, b));
                let i = f - self.first;
                let s = &mut Arc::make_mut(&mut self.samples)[i];
                s[0] = wrap(yaw - self.bearing[i]);
                s[1] = pitch;
                s[2] += w * (h / self.extent[1] - s[2]);
            }
        }
    }

    // Retain all stored samples, including dormant handles outside the
    // active interval. Only newly uncovered holes need interpolation.
    pub fn join(&self, other: &Self, c: &Clip, level: u8) -> Self {
        let first = self.first.min(other.start);
        let end = self.limit().max(other.end);
        let mut out = self.clone();
        out.first = first;
        out.start = self.start.min(other.start);
        out.end = self.end.max(other.end);
        let mut samples = Vec::with_capacity(end - first);
        let mut bearings = Vec::with_capacity(end - first);
        for f in first..end {
            if !other.contains(f) && (self.first..self.limit()).contains(&f) {
                samples.push(self.samples[f - self.first]);
                bearings.push(self.bearing[f - self.first]);
                continue;
            }
            let bearing = c.rig.bearing(f, level);
            let [yaw, pitch, h, q] = if other.contains(f) {
                other.world_sample(f)
            } else {
                let (a, b) = if f < self.first {
                    (other, self)
                } else {
                    (self, other)
                };
                let l = a.limit() - 1;
                let r = b.first;
                let t = ease((f - l) as f32 / (r - l) as f32);
                let left = a.world_sample(l);
                let right = b.world_sample(r);
                [
                    wrap(left[0] + t * wrap(right[0] - left[0])),
                    left[1] + t * (right[1] - left[1]),
                    left[2] + t * (right[2] - left[2]),
                    0.,
                ]
            };
            samples.push([wrap(yaw - bearing), pitch, h / self.extent[1], q]);
            bearings.push(bearing);
        }
        out.samples = Arc::new(samples);
        out.bearing = Arc::new(bearings);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> Track {
        let mut t = Track::world(100, vec![[179., 12., 4., 0.9]; 100], 30.);
        t.start = 110;
        t.end = 190;
        t.offset = [8., 3.];
        t.mode = FollowMode::Pan;
        for p in &mut Arc::make_mut(&mut t.samples)[35..55] {
            p[3] = 0.;
        }
        t
    }
    #[test]
    fn ranges_respect_cut_gaps_and_confident_samples() {
        let mut e = Edit::new(250);
        e.tracking = Some(path());
        assert_eq!(Tool::Recover.range(&e, 138..180, 140).unwrap(), 138..155);
        assert_eq!(Tool::Recover.range(&e, 90..200, 100).unwrap(), 90..110);
        assert_eq!(Tool::Recover.range(&e, 90..200, 196).unwrap(), 190..200);
        assert!(Tool::Recover.range(&e, 90..200, 131).is_err());
        assert_eq!(Tool::Pin(20).range(&e, 125..180, 135).unwrap(), 125..156);
        assert_eq!(Tool::Retrack(30).range(&e, 90..200, 170).unwrap(), 140..190);
        assert!(Tool::Retrack(0).range(&e, 120..130, 128).is_err());
        assert!(Tool::Pin(usize::MAX).range(&e, 120..130, 128).is_err());
        assert!(Tool::Pin(10).range(&e, 120..130, 130).is_err());
    }

    #[test]
    fn pin_crosses_wrap_and_preserves_confidence_outside_seed() {
        let mut t = path();
        t.bearing = Arc::new((0..100).map(|i| (i as f32 - 40.) * 2.).collect());
        let out = t.pin(135..146, 140, 5, direction(-175., 6.), 6f32.to_radians());
        assert_eq!(&out.samples[..35], &t.samples[..35]);
        assert_eq!(&out.samples[46..], &t.samples[46..]);
        assert_eq!(out.gaps(0, 210), vec![[135, 140], [141, 155]]);
        assert_eq!(
            (out.mode, out.start, out.end, out.offset),
            (t.mode, t.start, t.end, t.offset)
        );
        let [x, y, s, q] = out.samples[40];
        assert!(
            (x + 175.).abs() < 1e-3 && (y - 6.).abs() < 1e-3 && (s - 6.).abs() < 1e-3 && q == 1.
        );
        assert!(out.samples[35..46].iter().all(|p| p[0].abs() > 173.));
        assert!(out.valid(200));
    }
    #[test]
    fn partial_retrack_protects_a_known_point_and_keeps_the_old_extent() {
        let old = path();
        let mut found = Track::world(127, vec![[-177., -3., 3., 0.8]; 10], 30.);
        found.extent[1] *= 2.;
        Arc::make_mut(&mut found.samples)[2][3] = 0.;
        let out = old.patch(&found, 132);
        assert_eq!(out.samples[29], old.samples[29]);
        assert_eq!(&out.samples[..27], &old.samples[..27]);
        assert_eq!(&out.samples[37..], &old.samples[37..]);
        assert_eq!(out.samples[32], [-177., -3., 6., 0.8]);
        assert_eq!(out.extent, old.extent);
        assert!(out.samples[27][0].abs() > 178.);
        assert_eq!(out.gaps(0, 200), vec![[137, 155]]);
    }

    #[test]
    fn recovery_tapers_only_adjacent_estimates_in_the_analysis_window() {
        let mut t = path();
        let found = Track::world(139, vec![[-160., 6., 8., 1.]; 5], 30.);
        Arc::make_mut(&mut t.samples)[39..44].copy_from_slice(&found.samples);
        let old = t.clone();
        t.bridge(&found, 137..180);
        assert_eq!(t.gaps(0, 200), old.gaps(0, 200));
        assert_eq!(&t.samples[..37], &old.samples[..37]);
        assert_eq!(&t.samples[55..], &old.samples[55..]);
        assert!(wrap(t.samples[44][0] + 160.).abs() < 1.);
        assert!(wrap(t.samples[54][0] - 179.).abs() < 1.);
    }
    #[test]
    fn occlusion_uses_world_bearings_and_never_moves_anchors() {
        let mut t = path();
        t.bearing = Arc::new((0..100).map(|i| (i as f32 - 20.) * 4.).collect());
        Arc::make_mut(&mut t.samples)[30][0] = 141.;
        let old = t.clone();
        assert!(t.occlusion(120, 135).is_err());
        assert!(t.occlusion(130, 120).is_err());
        assert_eq!(t, old);
        t.occlusion(120, 130).unwrap();
        assert_eq!(t.gaps(100, 200), vec![[121, 130], [135, 155]]);
        assert_eq!(&t.samples[..21], &old.samples[..21]);
        assert_eq!(&t.samples[30..], &old.samples[30..]);
        assert!(t.world_sample(125)[0].abs() > 179.9);
    }
    #[test]
    fn edge_support_requires_both_sides_of_the_box() {
        let patch = |bg: fn(usize) -> bool| {
            std::array::from_fn(|i| Vec3::splat(if bg(i % SIDE) { 0.9 } else { 0.15 }))
        };
        let edge = patch(|x| x < 5);
        let rider = patch(|x| !(5..12).contains(&x));
        assert!(support(&rider) > 0.7);
        assert!(support(&edge) < 0.01);
        assert!(support(&[Vec3::ONE; PIXELS]) < 0.01);
    }
}
