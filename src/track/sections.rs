//! Independent subject sections in source time. Keep the first path in
//! the original project field, followed by a sorted, nonoverlapping tail.
use super::{Edit, Handoff, Tool, Track, wrap};
use anyhow::{Result, ensure};
use std::ops::Range;

impl Edit {
    pub fn subjects(&self) -> impl Iterator<Item = &Track> {
        self.tracking.iter().chain(&self.more_tracks)
    }
    pub fn subject_count(&self) -> usize {
        usize::from(self.tracking.is_some()) + self.more_tracks.len()
    }
    pub fn subject(&self, i: usize) -> Option<&Track> {
        if i == 0 {
            self.tracking.as_ref()
        } else {
            self.more_tracks.get(i - 1)
        }
    }
    pub fn subject_mut(&mut self, i: usize) -> Option<&mut Track> {
        if i == 0 {
            self.tracking.as_mut()
        } else {
            self.more_tracks.get_mut(i - 1)
        }
    }
    /// Gaps select the nearer neighbor for extension, but never for rendering.
    pub fn nearest(&self, f: usize) -> Option<usize> {
        self.tracking.as_ref()?;
        let i = self.more_tracks.partition_point(|t| t.start <= f);
        let prev = self.subject(i)?;
        if let Some(next) = self.subject(i + 1)
            && f.saturating_sub(prev.end - 1) > next.start - f
        {
            return Some(i + 1);
        }
        Some(i)
    }
    pub fn subject_at(&self, f: usize) -> Option<&Track> {
        self.nearby(f).filter(|t| t.contains(f))
    }
    pub fn nearby(&self, f: usize) -> Option<&Track> {
        self.subject(self.nearest(f)?)
    }
    pub fn vacant(&self, f: usize, trim: Range<usize>) -> Option<Range<usize>> {
        if !trim.contains(&f) || self.tracking_at(f) {
            return None;
        }
        let mut range = trim;
        for t in self.subjects() {
            if t.end <= f {
                range.start = range.start.max(t.end)
            } else {
                range.end = range.end.min(t.start);
                break;
            }
        }
        Some(range)
    }
    /// Dormant samples can extend under a neighbor. Clamp only the active handles.
    pub fn handles(&self, i: usize) -> Option<Range<usize>> {
        let t = self.subject(i)?;
        let lo = i
            .checked_sub(1)
            .and_then(|j| self.subject(j))
            .map_or(t.first, |prev| prev.end.max(t.first));
        let hi = self
            .subject(i + 1)
            .map_or(t.limit(), |next| next.start.min(t.limit()));
        Some(lo..hi)
    }
    pub fn trim_subject(&mut self, i: usize, left: bool, f: usize) -> Option<usize> {
        let r = self.handles(i)?;
        let t = self.subject_mut(i)?;
        t.trim(left, f.clamp(r.start, r.end));
        Some(if left { t.start } else { t.end - 1 })
    }
    pub fn clear_subjects(&mut self) {
        self.tracking = None;
        self.more_tracks.clear()
    }
    pub fn remove_subject(&mut self, i: usize) {
        if i == 0 {
            self.tracking = (!self.more_tracks.is_empty()).then(|| self.more_tracks.remove(0));
        } else if i <= self.more_tracks.len() {
            self.more_tracks.remove(i - 1);
        }
    }
    pub(crate) fn check_subjects(&self, frames: usize) -> Result<()> {
        ensure!(
            self.tracking.is_some() || self.more_tracks.is_empty(),
            "Missing first subject"
        );
        let mut end = 0;
        for t in self.subjects() {
            ensure!(t.valid(frames), "Invalid subject track");
            ensure!(end <= t.start, "Subject tracks overlap");
            end = t.end;
        }
        Ok(())
    }
    pub(crate) fn split_subject(&mut self, i: usize, frame: usize) -> Result<()> {
        let Some(t) = self.subject_mut(i) else {
            anyhow::bail!("Unknown subject")
        };
        ensure!(
            t.start < frame && frame < t.end,
            "Split inside a subject track"
        );
        // Partition the dense arrays too. Repeated splits must not multiply
        // the on-disk sample count, and smoothing must stop at the boundary.
        let k = frame - t.first;
        let mut right = t.clone();
        right.first = frame;
        right.start = frame;
        right.samples = t.samples[k..].to_vec().into();
        right.bearing = t.bearing[k..].to_vec().into();
        t.end = frame;
        t.samples = t.samples[..k].to_vec().into();
        t.bearing = t.bearing[..k].to_vec().into();
        self.more_tracks.insert(i, right);
        Ok(())
    }
    /// Adjacent tracks hand off directly, without a detour through the
    /// manual camera. Only sample the other path near a shared edge.
    pub(crate) fn follow_subject(&self, f: usize, cam: &mut [f32; 4]) {
        let Some(i) = self.nearest(f) else { return };
        let Some(t) = self.subject(i).filter(|t| t.contains(f)) else {
            return;
        };
        let before = i
            .checked_sub(1)
            .and_then(|j| self.subject(j))
            .filter(|p| t.handoff != Handoff::Manual && p.end == t.start && p.end > self.start);
        let after = self
            .subject(i + 1)
            .filter(|p| p.handoff != Handoff::Manual && p.start == t.end && p.start < self.end);
        let bounds = (
            if before.is_some() {
                t.start
            } else {
                self.start
            },
            if after.is_some() { t.end } else { self.end },
        );
        let mut other = *cam;
        t.apply(f, bounds, cam);
        let (left, right, outgoing) = if let Some(next) = after
            && t.end - f <= t.ramp()
        {
            (t, next, true)
        } else if let Some(prev) = before
            && f - t.start < t.ramp()
        {
            (prev, t, false)
        } else {
            return;
        };
        let radius = left.ramp().min(right.ramp());
        if radius == 0 || right.handoff == Handoff::Cut {
            return;
        }
        let x = 0.5 + ((f as f64 - right.start as f64 + 0.5) / (2. * radius as f64)) as f32;
        if !(0.0..1.).contains(&x) {
            return;
        }
        let smooth = if right.handoff == Handoff::Linear {
            x
        } else {
            x * x * (3. - 2. * x)
        };
        let (path, edge, mix) = if outgoing {
            (right, right.start, smooth)
        } else {
            (left, left.end - 1, 1. - smooth)
        };
        path.apply(edge, (path.start, path.end), &mut other);
        // Transport the neighboring endpoint into this frame's gyro basis.
        if path.mode != super::FollowMode::Tilt {
            other[0] += path.bearing[edge - path.first] - t.bearing[f - t.first];
        }
        cam[0] = wrap(cam[0] + mix * wrap(other[0] - cam[0]));
        cam[1] += mix * (other[1] - cam[1]);
    }
}
impl Track {
    fn ramp(&self) -> usize {
        ((self.ease_seconds * self.fps).round() as usize).min((self.end - self.start) / 3)
    }
}
impl Tool {
    pub fn at(e: &Edit, trim: Range<usize>, f: usize) -> Self {
        if e.tracking.is_some()
            && let Some(free) = e.vacant(f, trim)
        {
            Self::Add(free.start, free.end)
        } else {
            Self::Replace
        }
    }
    /// Use the returned interval as the identity. Analysis is committed
    /// only against the exact snapshot from which the seed was resolved.
    pub fn install(self, e: &mut Edit, t: Track) -> Result<()> {
        if matches!(self, Self::Add(..)) {
            let i = e.subjects().take_while(|p| p.end <= t.start).count();
            ensure!(
                e.subject(i).is_none_or(|p| p.start >= t.end),
                "Subject tracks overlap"
            );
            if i == 0 {
                if let Some(old) = e.tracking.replace(t) {
                    e.more_tracks.insert(0, old);
                }
            } else {
                e.more_tracks.insert(i - 1, t);
            }
        } else if self == Self::Replace && e.more_tracks.is_empty() {
            e.tracking = Some(t);
        } else {
            let mut hits = e
                .subjects()
                .enumerate()
                .filter(|(_, p)| p.end > t.start && p.start < t.end);
            let Some((i, _)) = hits.next() else {
                anyhow::bail!("No subject at selection")
            };
            ensure!(hits.next().is_none(), "Subject tracks overlap");
            drop(hits);
            let slot = e.subject_mut(i).unwrap();
            // A new box changes the subject, not its incoming transition.
            *slot = Track {
                handoff: slot.handoff,
                ..t
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Follow;
    fn path(a: usize, b: usize, pan: f32) -> Track {
        let mut t = Track::world(a, vec![[pan, 5., 1., 1.]; b - a], 30.);
        t.smooth = 0.;
        t
    }
    fn pair() -> Edit {
        let mut e = Edit::new(120);
        Tool::Add(60, 120)
            .install(&mut e, path(60, 120, -170.))
            .unwrap();
        Tool::Add(0, 60).install(&mut e, path(0, 60, 170.)).unwrap();
        e
    }
    #[test]
    fn shared_edge_takes_the_short_arc_and_respects_cut_and_manual() {
        let mut e = pair();
        assert!(e.at(59)[0].abs() > 178. && e.at(60)[0].abs() > 178.);
        for f in 45..75 {
            assert!(wrap(e.at(f + 1)[0] - e.at(f)[0]).abs() < 2.);
        }
        let smooth = e.at(52);
        e.more_tracks[0].handoff = Handoff::Linear;
        assert!(e.at(52)[0] > smooth[0]);
        e.more_tracks[0].handoff = Handoff::Cut;
        assert_eq!(e.at(59)[0], 170.);
        assert_eq!(e.at(60)[0], -170.);
        e.more_tracks[0].handoff = Handoff::Manual;
        assert!(e.at(60)[0].abs() < 8.);
        e.more_tracks[0].handoff = Handoff::Smooth;
        e.start = 60;
        assert_eq!(e.at(60)[0], -170.);
    }
    #[test]
    fn handoff_transports_endpoints_and_leaves_manual_axes_alone() {
        let mut e = pair();
        for t in e.tracking.iter_mut().chain(&mut e.more_tracks) {
            t.mode = super::super::FollowMode::Pan;
            for i in 0..60 {
                let bearing = (t.start + i) as f32;
                std::sync::Arc::make_mut(&mut t.bearing)[i] = bearing;
                std::sync::Arc::make_mut(&mut t.samples)[i][0] = 90. - bearing;
            }
        }
        e.camera = [2., 3., 4., 88.];
        for f in 45..75 {
            assert_eq!(e.at(f), [90. - f as f32, 3., 4., 88.]);
        }
    }
    #[test]
    fn split_serialize_repair_and_remove_are_local() {
        let mut e = pair();
        let original = e.clone();
        let change = |e: &mut Edit, body| {
            serde_json::from_value::<Follow>(body)
                .unwrap()
                .apply(e, 120)
        };
        use serde_json::json;
        assert!(change(&mut e, json!({"mode":"pan"})).is_err());
        assert!(change(&mut e, json!({"split":60})).is_err());
        assert!(Tool::Add(40, 65).install(&mut e, path(40, 65, 0.)).is_err());
        assert_eq!(e, original);
        change(&mut e, json!({"split":90})).unwrap();
        assert_eq!(e.subjects().map(|p| p.samples.len()).sum::<usize>(), 120);
        change(
            &mut e,
            json!({"at":110,"smooth":35,"offset":[13,0],"handoff":"cut"}),
        )
        .unwrap();
        assert_eq!(e.at(110)[0], -157.);
        assert_eq!(e.at(77)[0], -170.);
        let mut loaded: Edit = serde_json::from_slice(&serde_json::to_vec(&e).unwrap()).unwrap();
        loaded.validate(120).unwrap();
        assert_eq!(loaded, e);
        change(&mut loaded, json!({"at":1,"remove":true})).unwrap();
        assert_eq!(loaded.tracking.as_ref().unwrap().start, 60);
        loaded.more_tracks[0].start = 70;
        assert!(loaded.validate(120).is_err());
    }
    #[test]
    fn dormant_handles_stop_at_neighbors_and_gaps_bake_to_manual() {
        let mut e = Edit::new(120);
        let mut a = path(0, 120, 50.);
        a.end = 35;
        e.tracking = Some(a);
        Tool::Add(65, 100)
            .install(&mut e, path(65, 100, -55.))
            .unwrap();
        assert!(Tool::Add(55, 70).range(&e, 0..120, 60).is_err());
        assert_eq!(Tool::Recover.range(&e, 0..120, 40).unwrap(), 35..65);
        assert_eq!(e.trim_subject(0, false, 90), Some(64));
        e.trim_subject(0, false, 35);
        e.set_camera(45, [15., -15., 2., 70.], true);
        let manual = e.at(45);
        e.bake_track();
        assert_eq!(e.subject_count(), 0);
        for i in 35..65 {
            assert_eq!(e.at(i), manual);
        }
    }
}
