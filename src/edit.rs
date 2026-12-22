//! Serializable edits, camera automation and timeline geometry.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Edit {
    #[serde(default)]
    pub color: crate::color::Color,
    #[serde(default = "yes")]
    pub flow: bool,
    /// Unified camera model. Zero is rectilinear, one is stereographic.
    #[serde(default)]
    pub curvature: f32,
    /// Optional row-dependent compression for wide 16:9 action footage.
    #[serde(default)]
    pub action_lens: bool,
    #[serde(default)]
    pub easing: u8,
    #[serde(default)]
    pub blur: u8,
    #[serde(default)]
    pub tracking: Option<crate::track::Track>,
    #[serde(default)]
    pub hardware: bool,
    #[serde(default = "balanced")]
    pub quality: u8,
    #[serde(default)]
    pub tone: [f32; 5], // blacks, whites, gamma, vibrance, hue
    #[serde(default = "full")]
    pub lut_strength: f32,
    #[serde(default)]
    pub sound: Sound,
    pub start: usize,
    pub end: usize,
    pub camera: [f32; 4], // pan, tilt, roll, horizontal field of view
    pub keys: Vec<(usize, [f32; 4])>,
    pub grade: [f32; 7], // EV, contrast, saturation, warmth, tint, shadows, highlights
    pub lut: Option<PathBuf>,
    pub level: u8,
    pub format: u8,
    pub size: u8,
    pub hevc: bool,
    pub audio: bool,
}
fn balanced() -> u8 {
    1
}
fn yes() -> bool {
    true
}
fn full() -> f32 {
    100.
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Sound {
    pub track: Option<PathBuf>,
    pub start: f32,
    pub offset: f32,
    pub duration: f32,
    pub volume: f32,
    pub original: f32,
    pub fade_in: f32,
    pub fade_out: f32,
}
impl Default for Sound {
    fn default() -> Self {
        Self {
            track: None,
            start: 0.,
            offset: 0.,
            duration: 0.,
            volume: 65.,
            original: 100.,
            fade_in: 0.,
            fade_out: 0.,
        }
    }
}
impl Edit {
    pub fn new(frames: usize) -> Self {
        Self {
            flow: true,
            curvature: 0.,
            action_lens: false,
            easing: 0,
            blur: 0,
            color: crate::color::Color::neutral(1),
            tracking: None,
            hardware: false,
            quality: 1,
            tone: [0.; 5],
            lut_strength: 100.,
            sound: Sound::default(),
            start: 0,
            end: frames,
            camera: [0., 0., 0., 100.],
            keys: vec![],
            grade: [0.; 7],
            lut: None,
            level: 1,
            format: 0,
            size: 1,
            hevc: false,
            audio: true,
        }
    }
    pub fn validate(&self, frames: usize) -> Result<()> {
        ensure!(
            self.start < self.end
                && self.end <= frames
                && (0.0..=1.).contains(&self.curvature)
                && self.easing <= 4
                && self.blur <= 3
                && self.level <= 3
                && self.format <= 3
                && self.size <= 3
                && self.quality <= 2,
            "Invalid project range or format"
        );
        ensure!(
            self.keys.windows(2).all(|k| k[0].0 < k[1].0) && self.keys.iter().all(|k| k.0 < frames),
            "Invalid keyframe order"
        );
        ensure!(
            self.tracking.as_ref().is_none_or(|t| t.valid(frames)),
            "Invalid subject track"
        );
        self.color.validate()?;
        ensure!(
            self.grade
                .iter()
                .chain(&self.tone)
                .enumerate()
                .all(|(i, v)| v.abs()
                    <= match i {
                        0 => 3.,
                        11 => 180.,
                        _ => 100.,
                    })
                && (0.0..=100.).contains(&self.lut_strength),
            "Color control out of range"
        );
        ensure!(
            self.keys
                .iter()
                .map(|k| &k.1)
                .chain([&self.camera])
                .all(|a| a.iter().all(|v| v.is_finite()) && (1.0..179.).contains(&a[3])),
            "Invalid camera field of view"
        );
        let m = &self.sound;
        ensure!(
            [
                m.start, m.offset, m.duration, m.original, m.volume, m.fade_in, m.fade_out
            ]
            .into_iter()
            .all(|v| v.is_finite() && (0.0..=86400.0).contains(&v)),
            "Invalid audio settings"
        );
        Ok(())
    }
    pub fn bake_track(&mut self) {
        if let Some(t) = &self.tracking {
            let (first, last) = (t.start, t.end - 1);
            let keys: Vec<_> = (first..=last)
                .filter(|&f| (f - first).is_multiple_of(5) || f == last)
                .map(|f| (f, self.at(f)))
                .collect();
            let a = self.keys.partition_point(|k| k.0 < first);
            let b = self.keys.partition_point(|k| k.0 <= last);
            self.keys.splice(a..b, keys);
            self.tracking = None;
        }
    }
    pub fn tracking_at(&self, f: usize) -> bool {
        self.tracking.as_ref().is_some_and(|t| t.contains(f))
    }
    pub fn retime(&mut self, index: usize, frame: usize, frames: usize) -> usize {
        let min = if index == 0 {
            0
        } else {
            self.keys[index - 1].0 + 1
        };
        let max = self.keys.get(index + 1).map_or(frames, |k| k.0) - 1;
        self.keys[index].0 = frame.clamp(min, max);
        self.keys[index].0
    }
    pub fn at(&self, f: usize) -> [f32; 4] {
        let mut cam = self.manual(f);
        if let Some(track) = &self.tracking
            && track.contains(f)
        {
            track.apply(f, (self.start, self.end), &mut cam);
            // In an equirectangular export turn the view in longitude only.
            // Tilting toward the subject would rotate the entire horizon.
            if self.format == 3 {
                cam[1] = 0.;
                cam[2] = 0.
            }
        }
        cam
    }
    fn manual(&self, f: usize) -> [f32; 4] {
        self.interpolate(f, |v| v)
    }
    /// Sample an untracked vertical crop without allocating a second path.
    /// Convert the two endpoints before interpolation, exactly like portrait().
    pub fn portrait_at(&self, f: usize) -> [f32; 4] {
        if self.format == 1 {
            return self.manual(f);
        }
        self.interpolate(f, Self::portrait_lens(self.format, self.curvature))
    }
    fn portrait_lens(format: u8, curvature: f32) -> impl Fn([f32; 4]) -> [f32; 4] {
        // Preserve the vertical span when cropping a landscape shot.
        let ratio = if format == 0 {
            (9f32 / 16.).powi(2)
        } else {
            9. / 16.
        };
        move |mut cam| {
            let half = cam[3].to_radians() * 0.5;
            let a = (half.sin() / (half.cos() + curvature) * ratio).atan();
            cam[3] = (2. * (a + (curvature * a.sin()).asin()))
                .to_degrees()
                .clamp(35., 175.);
            cam
        }
    }
    fn interpolate(&self, f: usize, convert: impl Fn([f32; 4]) -> [f32; 4]) -> [f32; 4] {
        let i = self.keys.partition_point(|k| k.0 <= f);
        match (i.checked_sub(1).map(|j| self.keys[j]), self.keys.get(i)) {
            (Some((a, x)), Some(&(b, y))) => {
                let (x, y) = (convert(x), convert(y));
                let t = (f - a) as f32 / (b - a) as f32;
                let t = match self.easing {
                    1 => t,
                    2 => t * t,
                    3 => t * (2. - t),
                    4 => 0.,
                    _ => t * t * (3. - 2. * t),
                };
                std::array::from_fn(|i| {
                    let delta = y[i] - x[i];
                    if i == 0 {
                        wrap(x[i] + t * wrap(delta))
                    } else {
                        x[i] + delta * t
                    }
                })
            }
            (Some((_, v)), _) | (_, Some(&(_, v))) => convert(v),
            _ => convert(self.camera),
        }
    }
    pub fn set_camera(&mut self, f: usize, mut v: [f32; 4], force_key: bool) {
        if self.tracking_at(f) && !force_key {
            let manual = self.manual(f);
            let shown = self.at(f);
            let t = self.tracking.as_mut().unwrap();
            if t.mode != crate::track::FollowMode::Tilt {
                t.offset[0] = wrap(t.offset[0] + wrap(v[0] - shown[0]));
                v[0] = manual[0];
            }
            if t.mode != crate::track::FollowMode::Pan {
                t.offset[1] = (t.offset[1] + v[1] - shown[1]).clamp(-180., 180.);
                v[1] = manual[1];
            }
            if v == manual {
                return;
            }
        }
        if self.keys.is_empty() && !force_key {
            self.camera = v;
            return;
        }
        match self.keys.binary_search_by_key(&f, |k| k.0) {
            Ok(i) => self.keys[i].1 = v,
            Err(i) => self.keys.insert(i, (f, v)),
        }
    }
    pub fn toggle_key(&mut self, f: usize) {
        if self.tracking_at(f) {
            self.bake_track()
        }
        self.camera = self.at(f);
        if let Ok(i) = self.keys.binary_search_by_key(&f, |k| k.0) {
            self.keys.remove(i);
        } else {
            self.set_camera(f, self.camera, true)
        }
    }
    pub fn dimensions(&self, preview: bool) -> (usize, usize) {
        if preview {
            return self.monitor(false, false);
        }
        // Preserve v0.4's 4K index in existing projects.
        let n = [80, 120, 240, 160][self.size as usize];
        match self.format {
            0 => (16 * n, 9 * n),
            1 => (9 * n, 16 * n),
            2 if self.size == 3 => (2048, 2048),
            2 => (10 * n, 10 * n),
            _ => (32 * n, 16 * n),
        }
    }
    pub fn monitor(&self, detail: bool, proxy: bool) -> (usize, usize) {
        let (w, h, square, panorama) = if detail {
            (3840, 2160, 2880, 4096)
        } else if proxy {
            (1280, 720, 864, 1536)
        } else {
            (2560, 1440, 2048, 3072)
        };
        match self.format {
            0 => (w, h),
            1 => (h, w),
            2 => (square, square),
            _ => (panorama, panorama / 2),
        }
    }
    /// Width from center to edge of the virtual camera plane. Keeping
    /// the angular field fixed lets a lens change preserve framing.
    pub(crate) fn radius(&self, fov: f32) -> f32 {
        let a = fov.to_radians() * 0.5;
        if self.curvature == 0. {
            a.tan()
        } else {
            a.sin() / (a.cos() + self.curvature)
        }
    }
    pub(crate) fn action_strength(&self) -> f32 {
        if self.action_lens && self.format == 0 {
            self.curvature * self.curvature
        } else {
            0.
        }
    }
    /// Relative to half the frame height. Fit a symmetric cubic to the
    /// 0014 reference, leaving yaw and pitch to the camera path. Keep
    /// this in sync with pixel() in stitch.wgsl.
    pub(crate) fn row_scale(&self, y: f32) -> glam::Vec2 {
        let t = (y * y).min(1.);
        glam::Vec2::ONE
            + self.action_strength() * glam::Vec2::new(0.05 - 0.165 * t, 0.025 - 0.044 * t)
    }
    pub(crate) fn ray(&self, x: f32, z: f32) -> glam::Vec3 {
        let k = self.curvature;
        if k == 0. {
            return glam::Vec3::new(x, 1., z);
        }
        // Intersect the ray from (0,-k,0) through the lens plane with
        // the unit sphere. Keep in sync with pixel() in stitch.wgsl.
        let r2 = x * x + z * z;
        let d = (k + (1. + (1. - k * k) * r2).sqrt()) / (1. + r2);
        glam::Vec3::new(x * d, d - k, z * d)
    }
    pub fn pov(&mut self) {
        self.format = 0;
        self.level = 1;
        self.curvature = 0.92;
        self.camera = [0., -47., 0., 172.];
    }
    pub fn smooth_pov(&mut self) {
        self.format = 0;
        self.level = 3;
        self.curvature = 1.;
        self.camera = [0., -47., 0., 170.];
    }
    pub fn portrait(&mut self) {
        if self.format != 1 {
            let convert = Self::portrait_lens(self.format, self.curvature);
            self.camera = convert(self.camera);
            for (_, cam) in &mut self.keys {
                *cam = convert(*cam);
            }
        }
        self.format = 1;
        self.size = 1;
        self.hevc = false;
        self.quality = 1;
    }
}
pub fn wrap(a: f32) -> f32 {
    (a + 180.).rem_euclid(360.) - 180.
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Lut;
    use glam::Vec3;
    #[test]
    fn shortest_arc_and_hold() {
        let mut e = Edit::new(30);
        e.set_camera(5, [170., 10., 0., 70.], true);
        e.set_camera(15, [-170., 20., 0., 90.], true);
        assert_eq!(e.at(10), [-180., 15., 0., 80.]);
        assert_eq!(e.at(20), e.at(15));
        e.toggle_key(15);
        e.toggle_key(5);
        assert_eq!(e.at(0)[0], 170.);
    }
    #[test]
    fn lut_interpolates() {
        let l = Lut::parse("LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1")
            .unwrap();
        let v = Vec3::new(0.1, 0.7, 1.);
        assert!((l.apply(v) - v).length() < 1e-6);
        assert!(Lut::parse("LUT_3D_SIZE 33").is_err());
    }
}

#[test]
fn retime_does_not_overwrite_neighbors() {
    let mut e = Edit::new(100);
    for f in [10, 20, 30] {
        e.toggle_key(f)
    }
    assert_eq!(e.retime(1, 0, 100), 11);
    assert_eq!(e.retime(1, 90, 100), 29);
    assert_eq!(e.retime(2, 200, 100), 99);
    e.validate(100).unwrap();
}

#[test]
fn portrait_preserves_camera_span_and_legacy_size() {
    let mut e = Edit::new(240);
    e.size = 2;
    assert_eq!(e.dimensions(false), (3840, 2160));
    assert_eq!(e.monitor(false, false), (2560, 1440));
    e.toggle_key(12);
    e.portrait();
    assert_eq!(e.monitor(false, false), (1440, 2560));
    assert_eq!(e.dimensions(false), (1080, 1920));
    assert!((e.at(12)[3] - 41.33).abs() < 0.1);
    let first = e.clone();
    e.portrait();
    assert_eq!(first, e);
    e.format = 3;
    assert_eq!(e.monitor(false, false), (3072, 1536));
}

#[test]
fn eased_angles_cross_the_seam() {
    let mut e = Edit::new(11);
    e.keys = vec![(0, [170., 0., 0., 80.]), (10, [-170., 20., 0., 90.])];
    for (mode, expected) in [(0, 2.08), (1, 4.), (2, 0.8), (3, 7.2), (4, 0.)] {
        e.easing = mode;
        let cam = e.at(2);
        assert!((cam[0] - 170. - expected).abs() < 0.0001);
        assert!((cam[1] - expected).abs() < 0.0001);
        assert_eq!(e.at(10)[0], -170.);
    }
    e.blur = 4;
    assert!(e.validate(11).is_err());
}

#[test]
fn lens_round_trip_and_legacy_documents() {
    let mut legacy = serde_json::to_value(Edit::new(150)).unwrap();
    legacy.as_object_mut().unwrap().remove("curvature");
    let mut e: Edit = serde_json::from_value(legacy).unwrap();
    assert_eq!(e.curvature, 0.);
    for k in [0., 0.35, 0.92, 1.] {
        e.curvature = k;
        for angle in [35., 100., 172., 175.] {
            let x = e.radius(angle);
            let ray = e.ray(x, 0.).normalize();
            assert!((ray.x.atan2(ray.y).to_degrees() * 2. - angle).abs() < 0.001);
            let ray = e.ray(x, -0.2).normalize();
            assert!((ray.x / (ray.y + k) - x).abs() < 0.001);
        }
    }
    e.pov();
    let half = e.radius(e.camera[3]) * 9. / 16.;
    e.portrait();
    assert!((e.radius(e.camera[3]) * 16. / 9. - half).abs() < 0.001);
    for k in [-0.1, 1.1, f32::NAN] {
        e.curvature = k;
        assert!(e.validate(150).is_err());
    }
}
