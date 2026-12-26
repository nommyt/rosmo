//! Portable, explicit project documents. These never write the GUI autosave.
use crate::{color::Lut, edit::Edit, extensions, media::Clip, track};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub version: u8,
    pub revision: u64,
    pub source: PathBuf,
    pub frames: usize,
    pub edit: Edit,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    pub marks: Option<Vec<crate::markers::Mark>>,
    pub note: Option<String>,
    pub revision: u64,
    pub preset: Option<String>,
    pub look: Option<PathBuf>,
    pub track_file: Option<PathBuf>,
    pub follow: Option<Follow>,
    pub camera_move: Option<crate::sequence::CameraMove>,
    pub set: Option<Value>,
    pub keyframe: Option<Keyframe>,
    pub key_range: Option<crate::edit::KeyRange>,
    pub connection: Option<crate::edit::Connection>,
}
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Follow {
    pub at: Option<usize>,
    pub handoff: Option<track::Handoff>,
    pub split: Option<usize>,
    pub remove: Option<bool>,
    pub bridge: Option<[usize; 2]>,
    pub start: Option<usize>,
    pub end: Option<usize>,
    pub smooth: Option<f32>,
    pub offset: Option<[f32; 2]>,
    pub mode: Option<track::FollowMode>,
    pub ease_seconds: Option<f32>,
}
impl Follow {
    pub fn apply(self, e: &mut Edit, frames: usize) -> Result<()> {
        let i = match self.at.or(self.split).or(self.bridge.map(|a| a[0])) {
            Some(f) => e
                .nearest(f)
                .filter(|&i| e.subject(i).unwrap().contains(f))
                .context("No subject at source frame")?,
            None => {
                ensure!(e.more_tracks.is_empty(), "Choose a subject with follow.at");
                0
            }
        };
        let mut t = e.subject(i).cloned().context("No subject track")?;
        if self.remove == Some(true) || self.split.is_some() {
            ensure!(
                self.start.is_none()
                    && self.end.is_none()
                    && self.mode.is_none()
                    && self.handoff.is_none()
                    && self.ease_seconds.is_none()
                    && self.smooth.is_none()
                    && self.offset.is_none()
                    && self.bridge.is_none(),
                "Split or remove separately from follow adjustments"
            );
            if let Some(frame) = self.split {
                ensure!(self.remove != Some(true), "Choose split or remove");
                return e.split_subject(i, frame);
            }
            e.remove_subject(i);
            return Ok(());
        }
        if let Some(x) = self.start {
            t.start = x;
        }
        if let Some(x) = self.end {
            t.end = x;
        }
        if let Some(x) = self.smooth {
            t.smooth = x;
        }
        if let Some(x) = self.offset {
            t.offset = x;
        }
        if let Some(x) = self.handoff {
            t.handoff = x;
        }
        if let Some(x) = self.mode {
            t.mode = x;
        }
        if let Some(x) = self.ease_seconds {
            t.ease_seconds = x;
        }
        ensure!(t.valid(frames), "Invalid subject follow settings");
        if let Some([a, b]) = self.bridge {
            t.occlusion(a, b)?;
        }
        let window = e.handles(i).unwrap();
        ensure!(
            t.start >= window.start && t.end <= window.end,
            "Subject tracks overlap"
        );
        *e.subject_mut(i).unwrap() = t;
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    frame: usize,
    camera: [f32; 4],
}
pub fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    ensure!(fs::metadata(p)?.len() < 128_000_000, "Document too large");
    Ok(serde_json::from_reader(std::io::BufReader::new(
        fs::File::open(p)?,
    ))?)
}
pub fn write(p: &Path, v: &impl Serialize, replace: bool) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(
        p.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut out = std::io::BufWriter::new(tmp.as_file_mut());
    serde_json::to_writer(&mut out, v)?;
    out.flush()?;
    drop(out);
    if replace {
        tmp.persist(p)?;
    } else {
        tmp.persist_noclobber(p)?;
    }
    Ok(())
}
fn merge(dst: &mut Value, src: Value) -> Result<()> {
    if let Value::Object(fields) = src {
        for (k, v) in fields {
            merge(
                dst.get_mut(&k)
                    .with_context(|| format!("Unknown setting {k}"))?,
                v,
            )?;
        }
    } else {
        *dst = src
    }
    Ok(())
}
pub fn load_track(path: &Path, c: &Clip, level: u8) -> Result<track::Track> {
    let pack: track::File = read(path)?;
    ensure!(
        pack.version == 1
            && Some(std::ffi::OsStr::new(&pack.source)) == c.path.file_name()
            && pack.frames == c.frames
            && pack.track.valid(c.frames)
            && (pack.track.fps - c.fps as f32).abs() < 0.01,
        "Track must match the original clip"
    );
    let mut t = pack.track;
    if level != 2 {
        t.rebase(&c.rig, 2, level)
    }
    Ok(t)
}
impl Project {
    pub fn from_clip(c: &Clip, edit: Edit) -> Result<Self> {
        edit.validate(c.frames)?;
        Ok(Self {
            version: 1,
            revision: 0,
            source: c.path.canonicalize()?,
            frames: c.frames,
            edit,
        })
    }
    pub fn open(p: &Path) -> Result<Self> {
        let project: Self = read(p)?;
        ensure!(
            project.version == 1 && project.source.is_absolute(),
            "Unsupported project"
        );
        project.edit.validate(project.frames)?;
        Ok(project)
    }
    pub fn clip(&self) -> Result<Arc<Clip>> {
        let c = Clip::load(&self.source)?;
        ensure!(self.frames == c.frames, "Source length changed");
        Ok(c)
    }
    pub fn lut(&self) -> Result<Option<Arc<Lut>>> {
        self.edit.lut.as_deref().map(Lut::read).transpose()
    }
    pub fn apply(&mut self, c: &Clip, patch: Patch) -> Result<()> {
        ensure!(
            patch.revision == self.revision,
            "Revision mismatch. Inspect the latest project first"
        );
        let mut e = self.edit.clone();
        if let Some(name) = patch.preset {
            match name.as_str() {
                "reels" | "tiktok" => e.portrait(),
                "pov" | "smooth-pov" => {
                    ensure!(
                        c.rig.projection <= 0. && e.keys.is_empty() && e.tracking.is_none(),
                        "POV requires a 360 clip without existing camera automation"
                    );
                    if name == "smooth-pov" {
                        ensure!(c.rig.has_gyro(), "Smooth POV requires recorded attitude");
                        e.smooth_pov();
                    } else {
                        e.pov();
                    }
                }
                "landscape" => {
                    e.format = 0;
                    e.size = 3;
                }
                "panorama" => {
                    e.format = 3;
                    e.size = 1;
                }
                _ => anyhow::bail!("Unknown preset"),
            }
        }
        if let Some(path) = patch.look {
            extensions::apply_look(&path, &mut e, &extensions::data_dir())?;
        }
        if let Some(set) = patch.set {
            ensure!(set.is_object(), "set must be an object");
            if let Some(track) = set.get("tracking") {
                ensure!(track.is_null(), "Use track_file or track to add a track")
            }
            let level = e.level;
            // Keep dense per-frame tracking samples out of the JSON merge.
            ensure!(
                set.get("more_tracks").is_none(),
                "Use tracking commands to change subject sections"
            );
            ensure!(
                set.get("connections").is_none(),
                "Edit one connection using connection.frame and connection.curve"
            );
            if set.get("keys").is_some() {
                e.connections.clear();
            }
            let others = std::mem::take(&mut e.more_tracks);
            let current = e.tracking.take();
            let preserve = set.get("tracking").is_none();
            let mut value = serde_json::to_value(e)?;
            merge(&mut value, set)?;
            e = serde_json::from_value(value)?;
            if preserve {
                e.tracking = current;
                e.more_tracks = others;
            }
            e.validate(c.frames)?;
            let next_level = std::mem::replace(&mut e.level, level);
            e.set_level(&c.rig, next_level);
        }
        if let Some(marks) = patch.marks {
            for change in marks {
                change.apply(&mut e.marks, 0..c.frames)?;
            }
        }
        if let Some(path) = patch.track_file {
            e.clear_subjects();
            e.tracking = Some(load_track(&path, c, e.level)?)
        }
        if let Some(f) = patch.follow {
            if let Some(frame) = f.split {
                ensure!(frame > e.start && frame < e.end, "Split inside clip trim");
            }
            if let Some([a, b]) = f.bridge {
                ensure!(a >= e.start && b < e.end, "Bridge outside clip trim");
            }
            f.apply(&mut e, c.frames)?;
        }
        if let Some(kind) = patch.camera_move {
            ensure!(
                patch.keyframe.is_none(),
                "Apply a camera move and a keyframe in separate edits"
            );
            e.validate(c.frames)?;
            let (first, last) = (e.start, e.end - 1);
            kind.apply(&mut e, first, last)?;
        }
        if let Some(k) = patch.keyframe {
            ensure!(
                k.frame < c.frames && !e.tracking_at(k.frame),
                "Keyframe outside source or covered by tracking"
            );
            e.set_camera(k.frame, k.camera, true);
        }
        if let Some(range) = patch.key_range {
            e.edit_keys(e.start..e.end, c.fps, range)?;
        }
        if let Some(m) = patch.connection {
            e.connect(m.frame, m.curve)?;
        }
        if let Some(path) = &mut e.lut {
            *path = path.canonicalize()?;
            Lut::read(path)?;
        }
        if let Some(path) = &mut e.sound.track {
            *path = path.canonicalize()?;
        }
        e.validate(c.frames)?;
        self.edit = e;
        Ok(())
    }
}
