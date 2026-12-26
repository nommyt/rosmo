//! Portable camera views. Store directions in the rider's stabilized frame,
//! never a recording's absolute compass heading or its IMU samples.
use crate::{
    edit::{Connections, Curve, Edit},
    media::Clip,
    project,
    track::orientation,
};
use anyhow::{Result, ensure};
use glam::{EulerRot, Quat};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    version: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    smooth: bool,
    camera: [f32; 4],
    curvature: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    action_lens: bool,
    #[serde(default)]
    bank: f32,
    format: u8,
    easing: u8,
    #[serde(default, skip_serializing_if = "Connections::is_empty")]
    connections: Connections,
    // Integer offsets in the source trim, including its two endpoints.
    frames: usize,
    keys: Vec<(usize, [f32; 4])>,
}

fn relative(basis: Quat, camera: [f32; 4]) -> [f32; 4] {
    let (yaw, tilt, roll) = (basis * orientation(camera)).to_euler(EulerRot::ZXY);
    [
        -yaw.to_degrees(),
        tilt.to_degrees(),
        roll.to_degrees(),
        camera[3],
    ]
}

impl View {
    pub fn capture(c: &Clip, e: &Edit, frame: usize) -> Result<Self> {
        e.validate(c.frames)?;
        ensure!(
            c.rig.has_gyro() && e.format != 3,
            "Select a reframed Osmo clip with motion data"
        );
        ensure!(
            (e.start..e.end).contains(&frame),
            "Select a frame within the trim"
        );
        let angle = |f| {
            let camera = e.at(f);
            if matches!(e.level, 1 | 3) {
                camera
            } else {
                relative(c.rig.pose(f, 1).inverse() * c.rig.pose(f, e.level), camera)
            }
        };
        let mut keys = vec![];
        if e.tracking.is_none() && !e.keys.is_empty() && e.end - e.start > 1 {
            keys.push((0, angle(e.start)));
            for &(f, _) in &e.keys {
                if f > e.start && f < e.end - 1 {
                    keys.push((f - e.start, angle(f)));
                }
            }
            keys.push((e.end - e.start - 1, angle(e.end - 1)));
        }
        // Saved keys are relative to the trim. If the first key was
        // synthesized at a trim boundary, keep its parent move's style.
        let connections = keys
            .windows(2)
            .filter_map(|w| {
                let m = e.connection(e.start + w[0].0)?;
                (!m.inherited).then_some((w[0].0, m.curve))
            })
            .collect();
        Ok(Self {
            connections,
            version: 1,
            smooth: e.level == 3,
            camera: angle(frame),
            curvature: e.curvature,
            action_lens: e.action_lens,
            bank: e.bank,
            format: e.format,
            easing: e.easing,
            frames: e.end - e.start,
            keys,
        })
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        project::write(path, self, false)
    }
    pub fn load(path: &Path, c: &Clip, e: &Edit, path_mode: bool) -> Result<Edit> {
        ensure!(
            c.rig.has_gyro(),
            "Choose a dual-lens Osmo clip with motion data"
        );
        ensure!(
            std::fs::metadata(path)?.len() <= 16_000_000,
            "View preset too large"
        );
        let preset: Self = project::read(path)?;
        preset.apply(e, c.frames, path_mode)
    }
    fn apply(&self, e: &Edit, frames: usize, path_mode: bool) -> Result<Edit> {
        e.validate(frames)?;
        ensure!(
            e.keys.is_empty() && e.tracking.is_none(),
            "Use a clean camera view. Existing keys and tracking are protected"
        );
        ensure!(
            self.version == 1
                && self.frames > 0
                && self.format < 3
                && self.easing <= 4
                && (self.keys.is_empty()
                    || (self.frames > 1
                        && self.keys.first().unwrap().0 == 0
                        && self.keys.last().unwrap().0 == self.frames - 1))
                && self.keys.windows(2).all(|w| w[0].0 < w[1].0)
                && self
                    .keys
                    .iter()
                    .map(|k| &k.1)
                    .chain([&self.camera])
                    .all(|v| v[..3].iter().all(|x| x.is_finite() && x.abs() <= 3600.)
                        && (1.0..179.).contains(&v[3])),
            "Invalid gyro view"
        );
        Edit::check_curves(&self.keys, &self.connections)?;
        let mut out = e.clone();
        out.camera = self.camera;
        out.format = self.format;
        out.curvature = self.curvature;
        out.action_lens = self.action_lens;
        out.bank = self.bank;
        out.level = if self.smooth { 3 } else { 1 };
        out.easing = 0;
        if path_mode {
            ensure!(
                !self.keys.is_empty(),
                "No camera path saved. Load the angle instead"
            );
            out.easing = self.easing;
            for &(offset, cam) in &self.keys {
                let scaled = (offset as u128 * (e.end - e.start - 1) as u128
                    + (self.frames - 1) as u128 / 2)
                    / (self.frames - 1) as u128;
                let f = e.start + scaled as usize;
                ensure!(
                    out.keys.last().is_none_or(|k| k.0 < f),
                    "Trim too short for distinct keys. Extend the trim or load the angle"
                );
                out.keys.push((f, cam));
                if let Some(&curve) = self.connections.get(&offset) {
                    out.connections.insert(f, curve);
                }
            }
        }
        out.validate(frames)?;
        Ok(out)
    }
}

/// Add a correction between return keys. Never erase a nearby adjustment
/// or split an eased move in a way that changes it outside this interval.
pub fn correction(e: &Edit, frames: usize, f: usize, radius: usize, cam: [f32; 4]) -> Result<Edit> {
    e.validate(frames)?;
    ensure!(
        !e.tracking_at(f) && e.format != 3 && radius > 0 && (e.start..e.end).contains(&f),
        "Choose a frame in a reframed trim without subject tracking"
    );
    let mut out = e.clone();
    // Guard even a correction at the trim boundary if it is later extended.
    let a = f
        .saturating_sub(radius)
        .max(e.start)
        .min(f.saturating_sub(1));
    let b = f
        .saturating_add(radius)
        .min(e.end - 1)
        .max((f + 1).min(frames - 1));
    let open = e.vacant(f, 0..frames).unwrap();
    for edge in [a.max(open.start), b.min(open.end - 1)] {
        if edge == f
            || e.keys
                .iter()
                .any(|&(k, _)| (edge.min(f)..=edge.max(f)).contains(&k) && k != f)
        {
            continue;
        }
        let i = e.keys.partition_point(|k| k.0 < edge);
        if i > 0
            && i < e.keys.len()
            && !matches!(
                e.curve_from(e.keys[i - 1].0),
                Curve::Linear | Curve::Hold | Curve::Jump
            )
        {
            ensure!(
                e.keys[i - 1].1 == e.keys[i].1,
                "This span already has eased motion. Adjust its existing keys or choose a wider interval"
            );
        }
        out.set_camera(edge, e.at(edge), true);
    }
    out.set_camera(f, cam, true);
    out.validate(frames)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_camera_round_trips_when_mount_is_tilted() {
        for offset in [-179., -50., 0., 174.] {
            let basis = orientation([offset, 21., 30., 90.]);
            let cam = [140., -45., 17., 160.];
            let saved = relative(basis, cam);
            assert!(orientation(saved).dot(basis * orientation(cam)).abs() > 0.99999);
            assert_eq!(saved[3], cam[3]);
        }
    }

    #[test]
    fn local_keys_leave_rest_of_ride_unchanged() {
        let mut e = Edit::new(200);
        e.start = 10;
        e.end = 170;
        e.pov();
        let cam = [13., -5., 0., 140.];
        for f in [10, 80, 169] {
            let result = correction(&e, 200, f, 30, cam).unwrap();
            assert_eq!(result.at(f), cam);
            for i in 0..200 {
                if !(10..170).contains(&i) || f.abs_diff(i) >= 30 {
                    assert_eq!(result.at(i), e.at(i));
                }
            }
        }
        let fixed = correction(&e, 200, 60, 15, cam).unwrap();
        let twice = correction(&fixed, 200, 130, 10, cam).unwrap();
        for i in 0..120 {
            assert_eq!(fixed.at(i), twice.at(i));
        }
        assert!(correction(&e, 200, 11, 0, cam).is_err());
        assert!(correction(&e, 200, 170, 15, cam).is_err());
    }

    #[test]
    fn portable_path_fits_trim_preserving_media_settings() {
        let mut e = Edit::new(200);
        e.start = 20;
        e.end = 121;
        e.size = 2;
        e.grade[0] = 0.5;
        let cam = [0., -47., 0., 172.];
        let mut preset = View {
            version: 1,
            smooth: false,
            camera: cam,
            format: 0,
            curvature: 0.92,
            action_lens: true,
            bank: 45.,
            easing: 1,
            connections: [(4, Curve::FastBoth)].into(),
            frames: 11,
            keys: vec![(0, cam), (4, [0., -12., 0., 140.]), (10, cam)],
        };
        let result = preset.apply(&e, 200, true).unwrap();
        assert_eq!(result.connection(61).unwrap().curve, Curve::FastBoth);
        assert_eq!(result.connection(59).unwrap().curve, Curve::Linear);
        assert!(result.action_lens);
        assert_eq!(result.bank, 45.);
        let mut legacy = serde_json::to_value(&preset).unwrap();
        legacy.as_object_mut().unwrap().remove("action_lens");
        legacy.as_object_mut().unwrap().remove("bank");
        assert_eq!(
            serde_json::from_value::<View>(legacy.clone()).unwrap().bank,
            0.
        );
        assert!(!serde_json::from_value::<View>(legacy).unwrap().action_lens);
        assert_eq!(
            result.keys.iter().map(|k| k.0).collect::<Vec<_>>(),
            vec![20, 60, 120]
        );
        assert_eq!((result.size, result.level, result.grade), (2, 1, e.grade));
        let single = preset.apply(&e, 200, false).unwrap();
        assert_eq!(single.at(60), cam);
        assert!(single.keys.is_empty() && single.connections.is_empty());
        e.end = 22;
        assert!(preset.apply(&e, 200, true).is_err());
        preset.version = 2;
        assert!(preset.apply(&e, 200, false).is_err());
    }
}
