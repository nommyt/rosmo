//! Input transforms, profile controls and the shared display transform.
use crate::edit::Edit;
use anyhow::{Context, Result, ensure};
use glam::{Vec2, Vec3};
use std::{fs, path::Path, sync::Arc};
pub const DJI_LUT: &str = "/Applications/DJI Studio.app/Contents/Resources/filter/LUT/LOG_Osmo360_DLogM/DJI Osmo 360 D-Log M to Rec.709 V1.cube";

#[derive(Debug)]
pub struct Lut {
    pub size: usize,
    pub(crate) table: Vec<Vec3>,
    pub(crate) id: u64,
    pub min: Vec3,
    pub scale: Vec3,
}
fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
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
            id: next_id(),
            size,
            min,
            scale: (size - 1) as f32 / (max - min),
        })
    }
    pub fn apply(&self, rgb: Vec3) -> Vec3 {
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
    pub fn apply(&self, p: Vec3) -> Vec3 {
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

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

/// Input transfer after the optional camera LUT. Old projects retain the
/// original display-space controls. New projects start in Rec.709.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Color {
    pub input: u8,   // legacy, Rec.709, sRGB
    pub profile: u8, // neutral, alpine, film, mono
    #[serde(default = "hundred")]
    pub mix: f32,
    pub shoulder: f32,
    pub low: f32,
    pub high: f32,
    pub bands: [[f32; 3]; 6], // hue degrees, saturation %, luminance %
}
fn hundred() -> f32 {
    100.
}
impl Color {
    pub fn neutral(input: u8) -> Self {
        Self {
            input,
            mix: 100.,
            ..Self::default()
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.input < 3
                && self.profile < 4
                && (0.0..=100.).contains(&self.mix)
                && (0.0..=100.).contains(&self.shoulder)
                && self.low.abs() <= 100.
                && self.high.abs() <= 100.
                && self
                    .bands
                    .iter()
                    .all(|b| b[0].abs() <= 60. && b[1].abs() <= 100. && b[2].abs() <= 100.),
            "Invalid color profile"
        );
        Ok(())
    }
}
const Y: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);
fn linear(x: f32, srgb: bool) -> f32 {
    if srgb {
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    } else if x < 0.081 {
        x / 4.5
    } else {
        ((x + 0.099) / 1.099).powf(1. / 0.45)
    }
}
fn rec709(x: f32) -> f32 {
    if x < 0.018 {
        4.5 * x
    } else {
        1.099 * x.powf(0.45) - 0.099
    }
}
fn gamut(rgb: Vec3) -> Vec3 {
    let y = rgb.dot(Y).clamp(0., 1.);
    let d = rgb - y;
    let k = ((1. - y) / d.max_element().max(1e-7))
        .min(y / (-d.min_element()).max(1e-7))
        .min(1.);
    (y + d * k).clamp(Vec3::ZERO, Vec3::ONE)
}
fn mixer(rgb: Vec3, bands: &[[f32; 3]; 6]) -> Vec3 {
    let hi = rgb.max_element();
    let span = hi - rgb.min_element();
    if span < 1e-6 {
        return rgb;
    }
    let h = if hi == rgb.x {
        (rgb.y - rgb.z) / span + 6.
    } else if hi == rgb.y {
        (rgb.z - rgb.x) / span + 2.
    } else {
        (rgb.x - rgb.y) / span + 4.
    };
    let i = h as usize % 6;
    let t = h.fract();
    let control = Vec3::from_array(bands[i])
        .lerp(Vec3::from_array(bands[(i + 1) % 6]), t * t * (3. - 2. * t));
    let y = rgb.dot(Y);
    let chroma =
        glam::Quat::from_axis_angle(Vec3::ONE.normalize(), control.x.to_radians()) * (rgb - y);
    Vec3::splat(y + span * control.z * 0.003) + (chroma - chroma.dot(Y)) * (1. + control.y * 0.01)
}
#[derive(PartialEq)]
struct Key {
    source: Option<u64>,
    color: Color,
    grade: [f32; 7],
    tone: [f32; 5],
    strength: f32,
}
// A transition alternates between two grades on every frame. Keep both
// tables warm without retaining an unbounded chain of slider edits.
type GradeCache = [Option<(Key, Arc<Lut>)>; 2];
thread_local! {static CACHE:RefCell<GradeCache>=const{RefCell::new([None,None])};}
/// Compile the same transform for Metal, Vulkan and Rayon, once per change.
/// Keep the input LUT at its native resolution when grading is bypassed.
pub fn compiled(e: &Edit, lut: Option<&Lut>) -> Option<Arc<Lut>> {
    let c = e.color;
    let bands = c.bands != [[0.; 3]; 6];
    let custom =
        bands || c.low != 0. || c.high != 0. || c.shoulder != 0. || (c.profile != 0 && c.mix > 0.);
    if !custom && (c.input == 0 || (c.input == 1 && e.grade == [0.; 7] && e.tone == [0.; 5])) {
        return None;
    }
    let key = Key {
        source: lut.map(|v| v.id),
        color: c,
        grade: e.grade,
        tone: e.tone,
        strength: e.lut_strength,
    };
    CACHE.with_borrow_mut(|cache| {
        if let Some(i) = cache
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|(old, _)| *old == key))
        {
            cache.swap(0, i);
            return cache[0].as_ref().map(|(_, table)| table.clone());
        }
        let mut grade = Grade::new(e, None);
        let [ev, _, _, w, t, ..] = e.grade;
        let gain = Vec3::new(w * 0.006, -t * 0.006, -w * 0.006).map(f32::exp2) * ev.exp2();
        if c.input != 0 {
            grade.gain = Vec3::ONE
        }
        let transform = |x: Vec3| {
            let mut p = lut.map_or(x, |l| x.lerp(l.apply(x), e.lut_strength * 0.01));
            if c.input != 0 {
                p = p.map(|v| linear(v, c.input == 2)) * gain;
            }
            if c.shoulder > 0. {
                let peak = p.max_element();
                let knee = 1. - c.shoulder * 0.008;
                if peak > knee {
                    let excess = peak - knee;
                    p *= (knee + excess / (1. + excess / (1. - knee))) / peak;
                }
            }
            if c.input != 0 {
                p = p.map(rec709)
            }
            p = grade.apply(p);
            if bands {
                p = mixer(p, &c.bands)
            }
            let y = p.dot(Y).clamp(0., 1.);
            let tint = Vec3::new(1., -0.16, -1.);
            let look = match c.profile {
                1 => {
                    Vec3::splat(y) + (p - y) * 1.14 + 0.22 * (y - 0.5) * y * (1. - y)
                        - tint * 0.09 * y * (1. - y)
                }
                2 => (p - 0.5) * 0.92 + 0.51 + tint * 0.14 * y * (1. - y),
                3 => Vec3::splat(y),
                _ => p,
            };
            gamut(
                p.lerp(look, c.mix * 0.01)
                    + tint * (c.low * (1. - y) + c.high * y) * y * (1. - y) * 0.007,
            )
        };
        const N: usize = 65;
        let table = (0..N.pow(3))
            .into_par_iter()
            .map(|i| {
                let p = Vec3::new((i % N) as f32, (i / N % N) as f32, (i / N / N) as f32)
                    / (N - 1) as f32;
                transform(p)
            })
            .collect();
        let table = Arc::new(Lut {
            table,
            id: next_id(),
            size: N,
            min: Vec3::ZERO,
            scale: Vec3::splat((N - 1) as f32),
        });
        cache[1] = cache[0].replace((key, table.clone()));
        Some(table)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_grades_reuse_both_tables_and_evict_the_colder_one() {
        let mut a = Edit::new(80);
        a.color.profile = 1;
        a.grade[0] = 0.5;
        let mut b = a.clone();
        b.grade[0] = 1.;
        let id = |e: &Edit| compiled(e, None).unwrap().id;
        let (x, y) = (id(&a), id(&b));
        assert_ne!(x, y);
        for _ in 0..4 {
            assert_eq!((id(&a), id(&b)), (x, y));
        }
        let mut c = a.clone();
        c.grade[0] = 2.;
        assert_ne!(id(&c), y);
        assert_eq!(id(&b), y);
        assert_ne!(id(&a), x);
    }

    #[test]
    fn transfer_and_profiles() {
        for k in 0..=1000 {
            let x = k as f32 / 1000.;
            assert!((rec709(linear(x, false)) - x).abs() < 0.0003);
        }
        let mut e = Edit::new(120);
        e.grade[0] = 1.;
        let lut = compiled(&e, None).unwrap();
        assert!((lut.apply(Vec3::splat(0.25)).x - rec709(linear(0.25, false) * 2.)).abs() < 0.0001);
        assert_eq!(compiled(&e, None).unwrap().id, lut.id);
        e.color.profile = 3;
        let bw = compiled(&e, None).unwrap().apply(Vec3::X);
        assert!(bw.x > 0.1 && (bw.x - bw.y).abs() < 0.0001);
        assert_eq!(mixer(Vec3::Y, &[[0.; 3]; 6]), Vec3::Y);
    }
}
