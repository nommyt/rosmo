//! Data-only extension packs. Each capability has one versioned, bounded
//! decoder. No downloaded code, paths, or network requests during inference.
use crate::{color::Lut, edit::Edit};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        })
        .join("rosmo")
}
fn write(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    let dir = path.parent().context("Choose a file")?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[derive(Serialize, Deserialize)]
struct Header {
    api: u32,
    capability: String,
    name: String,
    bytes: usize,
    sha256: String,
}
fn unpack<'a>(raw: &'a [u8], kind: &str) -> Result<(String, &'a [u8])> {
    let n = raw
        .iter()
        .take(4096)
        .position(|&v| v == b'\n')
        .context("Missing pack header")?;
    let h: Header = serde_json::from_slice(&raw[..n])?;
    let bytes = &raw[n + 1..];
    ensure!(h.api == 1 && h.capability == kind, "Unsupported extension");
    ensure!(
        !h.name.is_empty() && h.name.len() <= 96 && !h.name.chars().any(char::is_control),
        "Invalid pack name"
    );
    ensure!(
        h.bytes == bytes.len() && digest(bytes) == h.sha256,
        "Damaged extension"
    );
    Ok((h.name, bytes))
}
const LOOK: &str = "color.look.v1";
#[derive(Serialize, Deserialize)]
struct Look {
    #[serde(default)]
    color: crate::color::Color,
    grade: [f32; 7],
    tone: [f32; 5],
    strength: f32,
    cube: Option<String>,
}
pub fn save_look(path: &Path, e: &Edit) -> Result<()> {
    let cube = if let Some(p) = &e.lut {
        ensure!(fs::metadata(p)?.len() < 80_000_000, "LUT too large");
        let text = fs::read_to_string(p)?;
        Lut::parse(&text)?;
        Some(text)
    } else {
        None
    };
    let data = serde_json::to_vec(&Look {
        color: e.color,
        grade: e.grade,
        tone: e.tone,
        strength: e.lut_strength,
        cube,
    })?;
    ensure!(data.len() < 100_000_000, "Preset too large");
    let mut bytes = serde_json::to_vec(&Header {
        api: 1,
        capability: LOOK.into(),
        name: "Color preset".into(),
        bytes: data.len(),
        sha256: digest(&data),
    })?;
    bytes.push(b'\n');
    bytes.extend(data);
    write(path, &bytes, false)
}
pub fn apply_look(path: &Path, e: &mut Edit, dir: &Path) -> Result<Option<Arc<Lut>>> {
    ensure!(fs::metadata(path)?.len() < 100_004_096, "Preset too large");
    let raw = fs::read(path)?;
    let (_, bytes) = unpack(&raw, LOOK)?;
    let l: Look = serde_json::from_slice(bytes)?;
    for (i, v) in l.grade.iter().chain(&l.tone).enumerate() {
        ensure!(
            v.abs()
                <= match i {
                    0 => 3.,
                    11 => 180.,
                    _ => 100.,
                },
            "Invalid slider range"
        )
    }
    ensure!((0.0..=100.).contains(&l.strength), "Invalid LUT strength");
    l.color.validate()?;
    let (lut, file) = if let Some(text) = l.cube {
        ensure!(text.len() < 80_000_000, "LUT too large");
        let table = Arc::new(Lut::parse(&text)?);
        let path = dir
            .join("luts")
            .join(format!("{}.cube", digest(text.as_bytes())));
        if !path.exists() {
            write(&path, text.as_bytes(), false)?;
        } else {
            ensure!(
                fs::read(&path)? == text.as_bytes(),
                "Cached LUT has changed"
            )
        }
        (Some(table), Some(path))
    } else {
        (None, None)
    };
    e.color = l.color;
    e.grade = l.grade;
    e.tone = l.tone;
    e.lut_strength = l.strength;
    e.lut = file;
    Ok(lut)
}
#[derive(Debug)]
pub struct Model {
    pub name: String,
    w: Vec<f32>,
}
pub type Embedding = [f32; 24];
impl Model {
    fn parse(raw: &[u8]) -> Result<Self> {
        let (name, data) = unpack(raw, "tracking.embedding.v1")?;
        ensure!(data.len() == 40928, "Wrong embedding dimensions");
        let w: Vec<_> = data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&a| f32::from_le_bytes(a))
            .collect();
        ensure!(w.iter().all(|x| x.abs() <= 10000.), "Invalid weights");
        Ok(Self { name, w })
    }
    fn path() -> PathBuf {
        data_dir().join("extensions/tracker.rosmoext")
    }
    pub fn install(src: &Path) -> Result<Arc<Self>> {
        ensure!(fs::metadata(src)?.len() < 46000, "Invalid model length");
        let bytes = fs::read(src)?;
        let model = Arc::new(Self::parse(&bytes)?);
        write(&Self::path(), &bytes, true)?;
        Ok(model)
    }
    pub fn load(src: &Path) -> Result<Arc<Self>> {
        ensure!(fs::metadata(src)?.len() < 46000, "Invalid model length");
        Ok(Arc::new(Self::parse(&fs::read(src)?)?))
    }
    pub fn installed() -> Option<Arc<Self>> {
        Self::load(&Self::path()).ok()
    }
    pub fn remove() -> Result<()> {
        fs::remove_file(Self::path())?;
        Ok(())
    }
    // MobileNetV3 stem and depthwise block, with folded batch normalization.
    // The tracker stores (Y, R-G, B-G). Undo that transform before whitening.
    pub fn encode(&self, patch: &[glam::Vec3; 289]) -> Embedding {
        use glam::Vec3;
        let mut input = [Vec3::ZERO; 19 * 19];
        for (i, &p) in patch.iter().enumerate() {
            let g = p.x - 0.213 * p.y - 0.072 * p.z;
            input[20 + i / 17 * 19 + i % 17] = (Vec3::new(g + p.y, g, g + p.z)
                - Vec3::new(0.485, 0.456, 0.406))
                / Vec3::new(0.229, 0.224, 0.225);
        }
        let w = &self.w;
        let mut features = [0.; 400];
        for c in 0..16 {
            let mut layer = [0.; 121];
            let filter: [Vec3; 9] = std::array::from_fn(|k| {
                let i = c * 27 + k;
                Vec3::new(w[i], w[i + 9], w[i + 18])
            });
            for u in 0..81 {
                let pos = 2 * (u / 9 * 19 + u % 9);
                let mut x = w[432 + c];
                for k in 0..9 {
                    x += input[pos + k / 3 * 19 + k % 3].dot(filter[k])
                }
                layer[12 + u / 9 * 11 + u % 9] = x * (x + 3.).clamp(0., 6.) / 6.;
            }
            for u in 0..25 {
                let pos = 2 * (u / 5 * 11 + u % 5);
                let mut x = w[592 + c];
                for k in 0..9 {
                    x += layer[pos + k / 3 * 11 + k % 3] * w[448 + c * 9 + k]
                }
                features[25 * c + u] = x.max(0.);
            }
        }
        let mut out: Embedding = std::array::from_fn(|i| {
            let mut v = w[10208 + i];
            for (a, b) in features.iter().zip(&w[608 + 400 * i..]) {
                v += a * b
            }
            v
        });
        let norm = out.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
        for v in &mut out {
            *v /= norm
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_look_and_rejection() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("snow.rosmolook");
        let cube = d.path().join("test.cube");
        fs::write(&cube, format!("LUT_3D_SIZE 2\n{}", "0 0 0\n".repeat(8)))?;
        let mut e = Edit::new(120);
        e.lut = Some(cube.clone());
        e.color.profile = 2;
        e.color.bands[4][2] = 29.;
        e.grade[2] = 31.;
        e.tone[3] = 11.;
        e.lut_strength = 48.;
        save_look(&path, &e)?;
        fs::remove_file(cube)?;
        let mut target = Edit::new(30);
        assert!(apply_look(&path, &mut target, d.path())?.is_some());
        assert_eq!(
            (target.end, target.grade, target.tone, target.lut_strength),
            (30, e.grade, e.tone, 48.)
        );
        assert_eq!(target.color, e.color);
        Lut::read(target.lut.as_ref().unwrap())?;
        let before = target.clone();
        let mut bad = fs::read(&path)?;
        bad.pop();
        fs::write(&path, bad)?;
        assert!(apply_look(&path, &mut target, d.path()).is_err());
        assert_eq!(target, before);
        Ok(())
    }
    #[test]
    #[ignore = "Set ROSMO_MODEL to the Snow Match pack"]
    fn weights_match_torch() -> Result<()> {
        let mut raw = fs::read(std::env::var_os("ROSMO_MODEL").unwrap())?;
        let m = Model::parse(&raw)?;
        let p = glam::Vec3::new(0.213 * 0.485 + 0.715 * 0.456 + 0.072 * 0.406, 0.029, -0.05);
        let v = m.encode(&[p; 289]);
        for (a, b) in v
            .iter()
            .zip([-0.339635, -0.192096, 0.093312, -0.048245, -0.079000])
        {
            assert!((a - b).abs() < 0.0001)
        }
        *raw.last_mut().unwrap() ^= 1;
        assert!(Model::parse(&raw).is_err());
        Ok(())
    }
}
