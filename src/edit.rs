use crate::djmd::Rig;
use anyhow::{Context, Result, ensure};
use glam::{Mat3, Quat, Vec2, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    f32::consts::{PI, TAU},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const DJI_LUT: &str = "/Applications/DJI Studio.app/Contents/Resources/filter/LUT/LOG_Osmo360_DLogM/DJI Osmo 360 D-Log M to Rec.709 V1.cube";

#[derive(Debug)]
pub struct Lut {
    pub size: usize,
    pub table: Vec<Vec3>,
    pub min: Vec3,
    pub scale: Vec3,
}
impl Lut {
    pub fn read(path: &Path) -> Result<Arc<Self>> {
        ensure!(fs::metadata(path)?.len() < 80_000_000, "LUT too large");
        Self::parse(&fs::read_to_string(path)?).map(Arc::new)
    }
    pub(crate) fn parse(data: &str) -> Result<Self> {
        let (mut size, mut table, mut min, mut max) = (0usize, vec![], Vec3::ZERO, Vec3::ONE);
        for line in data.lines() {
            let mut it = line.split('#').next().unwrap().split_whitespace();
            let Some(key) = it.next() else { continue };
            match key {
                "TITLE" => continue,
                "LUT_3D_SIZE" => {
                    size = it.next().context("Missing size")?.parse()?;
                    continue;
                }
                _ => {}
            }
            let row = if key == "DOMAIN_MIN" || key == "DOMAIN_MAX" {
                it.collect::<Vec<_>>()
            } else {
                std::iter::once(key).chain(it).collect()
            };
            ensure!(row.len() == 3, "Expected a 3D .cube LUT");
            let value = Vec3::new(row[0].parse()?, row[1].parse()?, row[2].parse()?);
            ensure!(value.is_finite(), "Invalid LUT value");
            match key {
                "DOMAIN_MIN" => min = value,
                "DOMAIN_MAX" => max = value,
                _ => table.push(value),
            }
        }
        ensure!(
            (2..=129).contains(&size)
                && table.len() == size.pow(3)
                && (max - min).min_element() > 0.,
            "Invalid 3D LUT dimensions"
        );
        Ok(Self {
            table,
            size,
            min,
            scale: (size - 1) as f32 / (max - min),
        })
    }
    fn apply(&self, rgb: Vec3) -> Vec3 {
        let n = self.size;
        let xyz = ((rgb - self.min) * self.scale).clamp(Vec3::ZERO, Vec3::splat((n - 1) as f32));
        let i = xyz.floor().min(Vec3::splat((n - 2) as f32));
        let f = xyz - i;
        let start = i.x as usize + n * (i.y as usize + n * i.z as usize);
        let row = |j: usize| self.table[j].lerp(self.table[j + 1], f.x);
        let plane = |j| row(j).lerp(row(j + n), f.y);
        plane(start).lerp(plane(start + n * n), f.z)
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Edit {
    #[serde(default = "yes")]
    pub flow: bool,
    #[serde(default)]
    pub tracking: Option<crate::track::Track>,
    #[serde(default)]
    pub hardware: bool,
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
            tracking: None,
            hardware: false,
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
                && self.level <= 2
                && self.format <= 3
                && self.size <= 2,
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
        let i = self.keys.partition_point(|k| k.0 <= f);
        match (i.checked_sub(1).map(|j| self.keys[j]), self.keys.get(i)) {
            (Some((a, x)), Some(&(b, y))) => {
                let t = (f - a) as f32 / (b - a) as f32;
                let t = t * t * (3. - 2. * t);
                std::array::from_fn(|i| {
                    let delta = y[i] - x[i];
                    if i == 0 {
                        wrap(x[i] + t * wrap(delta))
                    } else {
                        x[i] + delta * t
                    }
                })
            }
            (Some((_, v)), _) | (_, Some(&(_, v))) => v,
            _ => self.camera,
        }
    }
    pub fn set_camera(&mut self, f: usize, mut v: [f32; 4], force_key: bool) {
        if self.tracking_at(f) && !force_key {
            let manual = self.manual(f);
            let shown = self.at(f);
            let t = self.tracking.as_mut().unwrap();
            t.offset[0] = wrap(t.offset[0] + wrap(v[0] - shown[0]));
            t.offset[1] = (t.offset[1] + v[1] - shown[1]).clamp(-180., 180.);
            if v[2..] == manual[2..] {
                return;
            }
            v[..2].copy_from_slice(&manual[..2]);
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
        let n = if preview {
            54
        } else {
            [80, 120, 240][self.size as usize]
        };
        match self.format {
            0 => (16 * n, 9 * n),
            1 => (9 * n, 16 * n),
            2 => (10 * n, 10 * n),
            _ if preview => (1080, 540),
            _ => (32 * n, 16 * n),
        }
    }
}
pub fn wrap(a: f32) -> f32 {
    (a + 180.).rem_euclid(360.) - 180.
}

pub struct Grade<'a> {
    pub gain: Vec3,
    tone: [f32; 5],
    strength: f32,
    hue: Vec2,
    contrast: f32,
    sat: f32,
    shadows: f32,
    highlights: f32,
    lut: Option<&'a Lut>,
}
impl<'a> Grade<'a> {
    pub fn new(e: &Edit, lut: Option<&'a Lut>) -> Self {
        let [ev, c, s, w, t, sh, hi] = e.grade;
        Self {
            tone: e.tone,
            strength: e.lut_strength / 100.,
            hue: Vec2::from_angle(e.tone[4].to_radians()),
            gain: Vec3::new(1. + w * 0.003, 1. - t * 0.003, 1. - w * 0.003) * 2f32.powf(ev / 2.2),
            contrast: 1. + c / 100.,
            sat: 1. + s / 100.,
            shadows: sh / 100.,
            highlights: hi / 100.,
            lut,
        }
    }
    fn apply(&self, p: Vec3) -> Vec3 {
        let p = self.lut.map_or(p, |l| p.lerp(l.apply(p), self.strength)) * self.gain;
        let p = (p - 0.45) * self.contrast + 0.45;
        let l = p.dot(Vec3::new(0.2126, 0.7152, 0.0722)).clamp(0., 1.);
        let change = l * (1. - l) * ((1. - l) * self.shadows + l * self.highlights);
        let [black, white, gamma, vibrance, _] = self.tone;
        let lum = l + change + black * 0.0025 * (1. - l).powi(3) + white * 0.0025 * l.powi(3);
        let sat = self.sat
            * (1. + vibrance * 0.01 * (1. - (p.max_element() - p.min_element()).clamp(0., 1.)));
        let mut chroma = p - l;
        if self.tone[4] != 0. {
            let axis = Vec3::splat(0.57735026);
            chroma = chroma * self.hue.x
                + axis.cross(chroma) * self.hue.y
                + axis * axis.dot(chroma) * (1. - self.hue.x);
        }
        let result = (chroma * sat + lum).clamp(Vec3::ZERO, Vec3::ONE);
        if gamma == 0. {
            result
        } else {
            result.powf(2f32.powf(-gamma / 100.))
        }
    }
}

// Two square fisheyes, packed left-to-right in RGB24 (proxy) or RGB48LE (master).
pub struct Frame {
    pub data: Vec<u8>,
    pub side: usize,
    pub deep: bool,
}
impl Frame {
    pub fn sample<const DEEP: bool>(&self, uv: Vec2, lens: usize) -> Vec3 {
        let n = self.side;
        let p = (uv * n as f32 - 0.5).clamp(Vec2::ZERO, Vec2::splat(n as f32 - 1.001));
        let base = p.x as usize + n * (lens + 2 * p.y as usize);
        let f = p.fract();
        let read = |j: usize| {
            if DEEP {
                let v = |i: usize| u16::from_le_bytes([self.data[i], self.data[i + 1]]) as f32;
                Vec3::new(v(6 * j), v(6 * j + 2), v(6 * j + 4)) / 65535.
            } else {
                Vec3::new(
                    self.data[3 * j] as f32,
                    self.data[3 * j + 1] as f32,
                    self.data[3 * j + 2] as f32,
                ) / 255.
            }
        };
        let row = |i| read(i).lerp(read(i + 1), f.x);
        row(base).lerp(row(base + n * 2), f.y)
    }
    pub fn render(
        &self,
        rig: &Rig,
        f: usize,
        edit: &Edit,
        lut: Option<&Lut>,
        dims: (usize, usize),
    ) -> Vec<u8> {
        let flow = crate::flow::Flow::new(self, rig, edit.flow && dims.0 > 200);
        self.with_flow(rig, f, edit, lut, dims, &flow)
    }
    pub fn with_flow(
        &self,
        rig: &Rig,
        f: usize,
        edit: &Edit,
        lut: Option<&Lut>,
        dims: (usize, usize),
        flow: &crate::flow::Flow,
    ) -> Vec<u8> {
        let request = Render {
            frame: self,
            rig,
            f,
            e: edit,
            lut,
            dims,
            flow,
        };
        if dims.0 > 200
            && let Some(out) = crate::gpu::try_render(&request)
        {
            return out;
        }
        request.cpu()
    }
}
pub struct Render<'a> {
    pub frame: &'a Frame,
    pub rig: &'a Rig,
    pub f: usize,
    pub e: &'a Edit,
    pub lut: Option<&'a Lut>,
    pub dims: (usize, usize),
    pub flow: &'a crate::flow::Flow,
}
impl Render<'_> {
    pub fn cpu(&self) -> Vec<u8> {
        if self.frame.deep {
            self.draw::<true>()
        } else {
            self.draw::<false>()
        }
    }
    pub fn rotation(&self) -> Quat {
        let (rig, f, e) = (self.rig, self.f, self.e);
        rig.pose(f, e.level) * crate::track::orientation(e.at(f))
    }
    fn draw<const DEEP: bool>(&self) -> Vec<u8> {
        let (rig, f, e, lut, (w, h)) = (self.rig, self.f, self.e, self.lut, self.dims);
        let fov = e.at(f)[3].to_radians();
        let rot = Mat3::from_quat(self.rotation());
        let mats = rig.lenses.each_ref().map(|l| Mat3::from_quat(l.rotation));
        let grade = Grade::new(e, lut);
        let zoom = 2. * (fov / 2.).tan() / w as f32;
        let stride = if DEEP { 6 } else { 4 };
        let mut buf = vec![0; w * h * stride];
        let pano = e.format == 3;
        let meridians: Vec<_> = if pano {
            (0..w)
                .map(|x| (((x as f32 + 0.5) / w as f32 - 0.5) * TAU).sin_cos())
                .collect()
        } else {
            vec![]
        };
        buf.par_chunks_mut(w * stride)
            .enumerate()
            .for_each(|(y, row)| {
                let v = h as f32 * 0.5 - y as f32 - 0.5;
                let (z, r) = (v * PI / h as f32).sin_cos();
                for (x, dst) in row.chunks_exact_mut(stride).enumerate() {
                    let ray = if pano {
                        let (s, c) = meridians[x];
                        Vec3::new(s * r, c * r, z)
                    } else {
                        Vec3::new((x as f32 + 0.5 - w as f32 * 0.5) * zoom, 1., v * zoom)
                    };
                    let mut pixel = Vec3::ZERO;
                    let mut weight = 0.;
                    let body = (rot * ray).normalize();
                    let (shift, seam) = self.flow.warp(body);
                    let off = Vec3::Y * shift;
                    let rays = [body - off, body + off];
                    for (j, m) in mats.iter().enumerate() {
                        let dir = *m * rays[j];
                        let (uv, a) = rig.lenses[j].project(dir.normalize());
                        let a = if !self.flow.0.is_empty() && body.y.abs() < 0.05 {
                            let t = (0.5 + (body.y - seam) * if j == 0 { -80. } else { 80. })
                                .clamp(0., 1.);
                            t * t * (3. - 2. * t)
                        } else {
                            a
                        };
                        if a > 0. {
                            pixel += self.frame.sample::<DEEP>(uv, j) * a;
                            weight += a
                        }
                    }
                    let rgb = grade.apply(pixel / weight.max(1e-6));
                    if DEEP {
                        for (out, c) in dst.as_chunks_mut::<2>().0.iter_mut().zip(rgb.to_array()) {
                            out.copy_from_slice(&((c * 65535. + 0.5) as u16).to_le_bytes());
                        }
                    } else {
                        dst.copy_from_slice(&[
                            (rgb.x * 255. + 0.5) as u8,
                            (rgb.y * 255. + 0.5) as u8,
                            (rgb.z * 255. + 0.5) as u8,
                            255,
                        ])
                    }
                }
            });
        buf
    }
}
#[cfg(test)]
mod tests {
    use super::*;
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
