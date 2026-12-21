//! Shared, frame-based sequence model. Ranges in the source are half-open.
//! Split segments share an immutable edit so keyframes and tracking stay in source time.
use crate::{audio, edit::Edit, project};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Cut,
    Dissolve,
    Wipe,
    Dip,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Join {
    pub kind: Kind,
    pub frames: usize,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub source: PathBuf,
    pub frames: usize,
    pub fps: f64,
    #[serde(default = "normal_speed")]
    pub speed: f64,
    pub start: usize,
    pub end: usize,
    pub edit: Arc<Edit>,
    #[serde(default = "default_audio")]
    pub has_audio: bool,
    pub volume: f32,
    pub join: Join,
}
fn normal_speed() -> f64 {
    1.
}
fn default_audio() -> bool {
    true
}
impl Segment {
    // Integer decimation can happen in FFmpeg before raw frames cross
    // the process boundary. Nonuniform cadence stays in the Rust sampler.
    pub(crate) fn stride(&self, rate: f64) -> usize {
        let ratio = self.fps * self.speed / rate;
        if ratio >= 2. && ratio.fract() == 0. && ratio <= 64. {
            ratio as usize
        } else {
            1
        }
    }
    pub fn len_at(&self, rate: f64) -> usize {
        let at = |n: usize| (n as f64 * rate / (self.fps * self.speed)).round() as usize;
        at(self.end).saturating_sub(at(self.start))
    }
    pub fn source_frame(&self, local: usize, rate: f64) -> usize {
        let source_rate = self.fps * self.speed;
        let first = (self.start as f64 * rate / source_rate).round();
        // Anchor at source zero so splitting a retimed segment keeps its cadence.
        let time = first + local as f64;
        let sample = if self.speed == 1. {
            (time * source_rate / rate).round()
        } else {
            ((time + 0.5) * (source_rate / rate)).floor()
        };
        (sample as usize).clamp(self.start, self.end - 1)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Music {
    pub path: PathBuf,
    pub start: f64,
    pub offset: f64,
    pub duration: f64,
    pub volume: f64,
    pub fade_in: f64,
    pub fade_out: f64,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub format: u8,
    pub size: u8,
    pub quality: u8,
    pub hevc: bool,
    pub hardware: bool,
}
impl Settings {
    pub fn from_edit(e: &Edit) -> Self {
        Self {
            format: e.format,
            size: e.size,
            quality: e.quality,
            hevc: e.hevc,
            hardware: e.hardware,
        }
    }
    pub fn apply(self, e: &mut Edit) {
        if self.format == 1 && e.format != 1 {
            e.portrait();
        }
        e.format = self.format;
        e.size = self.size;
        e.quality = self.quality;
        e.hevc = self.hevc;
        e.hardware = self.hardware;
    }
    pub fn edit(self) -> Edit {
        let mut e = Edit::new(1);
        self.apply(&mut e);
        e
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    pub version: u8,
    pub revision: u64,
    pub fps: f64,
    pub clips: Vec<Segment>,
    pub music: Option<Music>,
    pub output: Settings,
}
impl Default for Timeline {
    fn default() -> Self {
        Self {
            version: 1,
            revision: 0,
            fps: 30.,
            clips: vec![],
            music: None,
            output: Settings::from_edit(&Edit::new(1)),
        }
    }
}
#[derive(Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Trim {
        index: usize,
        start: Option<usize>,
        end: Option<usize>,
    },
    Split {
        index: usize,
        frame: usize,
    },
    Move {
        index: usize,
        to: usize,
    },
    Remove {
        index: usize,
    },
    Transition {
        index: usize,
        kind: Kind,
        #[serde(default)]
        frames: usize,
    },
    Motion {
        index: usize,
        easing: Option<u8>,
        blur: Option<u8>,
    },
    Speed {
        index: usize,
        speed: f64,
    },
    Volume {
        index: usize,
        volume: f32,
    },
    Music {
        path: PathBuf,
        start: Option<f64>,
        offset: Option<f64>,
        duration: Option<f64>,
        volume: Option<f64>,
        fade_in: Option<f64>,
        fade_out: Option<f64>,
    },
    ClearMusic,
    Output {
        format: Option<u8>,
        size: Option<u8>,
        quality: Option<u8>,
        hevc: Option<bool>,
        hardware: Option<bool>,
    },
}
#[derive(Clone, Copy)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}
impl Timeline {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".rosmo/timeline.json")
    }
    pub fn open(root: &Path) -> Result<Self> {
        ensure!(
            root.is_dir() && !root.join(".rosmo").is_symlink(),
            "Invalid project directory"
        );
        let p = Self::path(root);
        if !p.try_exists()? {
            return Ok(Self::default());
        }
        let mut t: Self = project::read(&p)?;
        for clip in &mut t.clips {
            if clip.source.is_relative() {
                clip.source = root.join(&clip.source);
            }
        }
        if let Some(m) = &mut t.music
            && m.path.is_relative()
        {
            m.path = root.join(&m.path);
        }
        t.validate()?;
        Ok(t)
    }
    pub fn save(&mut self, root: &Path) -> Result<()> {
        self.validate()?;
        let dir = root.join(".rosmo");
        ensure!(
            root.is_dir() && !dir.is_symlink(),
            "Invalid project directory"
        );
        fs::create_dir_all(&dir)?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("timeline.lock"))?;
        lock.lock()?;
        let path = Self::path(root);
        #[derive(Deserialize)]
        struct Stamp {
            revision: u64,
        }
        let current = if path.try_exists()? {
            project::read::<Stamp>(&path)?.revision
        } else {
            0
        };
        ensure!(
            self.revision == current,
            "Timeline changed on disk. Reload before editing"
        );
        let mut doc = self.clone();
        doc.revision = current.checked_add(1).context("Revision overflow")?;
        for c in &mut doc.clips {
            if let Ok(relative) = c.source.strip_prefix(root) {
                c.source = relative.into();
            }
        }
        if let Some(m) = &mut doc.music
            && let Ok(relative) = m.path.strip_prefix(root)
        {
            m.path = relative.into();
        }
        // Keep even large tracked projects within the shared document reader limit.
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        {
            use std::io::{BufWriter, Write};
            let mut out = BufWriter::new(tmp.as_file_mut());
            serde_json::to_writer(&mut out, &doc)?;
            out.flush()?;
        }
        ensure!(
            tmp.as_file().metadata()?.len() < 128_000_000,
            "Timeline exceeds the project document size limit"
        );
        tmp.persist(&path)?;
        self.revision = doc.revision;
        Ok(())
    }
    pub fn spans(&self) -> Vec<Span> {
        let mut start = 0;
        self.clips
            .iter()
            .map(|c| {
                let range = Span {
                    start,
                    end: start + c.len_at(self.fps),
                };
                start = range.end.saturating_sub(c.join.frames);
                range
            })
            .collect()
    }
    pub fn total(&self) -> usize {
        self.clips
            .iter()
            .map(|c| c.len_at(self.fps).saturating_sub(c.join.frames))
            .sum()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1 && (1.0..=240.).contains(&self.fps) && self.clips.len() <= 512,
            "Invalid timeline version, rate or clip count"
        );
        self.output.edit().validate(1)?;
        let mut incoming = 0;
        for (i, c) in self.clips.iter().enumerate() {
            ensure!(
                c.start < c.end
                    && c.end <= c.frames
                    && c.frames <= 1_000_000_000
                    && (1.0..=240.).contains(&c.fps)
                    && (0.25..=8.).contains(&c.speed)
                    && (0.0..=200.).contains(&c.volume),
                "Invalid clip {i} range, rate, speed or volume"
            );
            c.edit.validate(c.frames)?;
            let n = c.len_at(self.fps);
            ensure!(
                incoming < n
                    && c.join.frames < n - incoming
                    && (c.join.frames == 0) == (c.join.kind == Kind::Cut),
                "Clip {i} is too short for its transitions"
            );
            incoming = c.join.frames;
        }
        ensure!(
            incoming == 0,
            "The last clip cannot have an outgoing transition"
        );
        if let Some(m) = &self.music {
            ensure!(
                [m.start, m.offset, m.duration, m.fade_in, m.fade_out]
                    .iter()
                    .all(|n| (0.0..=86400.).contains(n))
                    && m.duration >= 0.001
                    && m.fade_in + m.fade_out <= m.duration + 1e-6
                    && (0.0..=200.).contains(&m.volume),
                "Invalid music range, fades or volume"
            );
        }
        Ok(())
    }
    pub fn insert(&mut self, index: usize, c: Segment) -> Result<()> {
        ensure!(index <= self.clips.len(), "Invalid insertion index");
        if self.clips.is_empty() {
            self.fps = c.fps;
            if self.revision == 0 {
                self.output = Settings::from_edit(&c.edit);
            }
        }
        self.clips.insert(index, c);
        self.validate()
    }
    pub fn change(&mut self, op: Change) -> Result<()> {
        let clip = |i: usize| -> Result<()> {
            ensure!(i < self.clips.len(), "Invalid clip index {i}");
            Ok(())
        };
        match op {
            Change::Trim { index, start, end } => {
                clip(index)?;
                let c = &mut self.clips[index];
                c.start = start.unwrap_or(c.start);
                c.end = end.unwrap_or(c.end);
            }
            Change::Split { index, frame } => {
                clip(index)?;
                let c = &mut self.clips[index];
                ensure!(
                    c.start < frame && frame < c.end,
                    "Split inside the selected clip"
                );
                let mut right = c.clone();
                right.start = frame;
                c.end = frame;
                c.join = Join::default();
                self.clips.insert(index + 1, right);
            }
            Change::Move { index, to } => {
                clip(index)?;
                clip(to)?;
                // Transitions belong to the boundaries when clips change order.
                let joins: Vec<_> = self.clips.iter().map(|c| c.join).collect();
                let c = self.clips.remove(index);
                self.clips.insert(to, c);
                for (c, j) in self.clips.iter_mut().zip(joins) {
                    c.join = j;
                }
            }
            Change::Remove { index } => {
                clip(index)?;
                self.clips.remove(index);
                if let Some(c) = self.clips.last_mut() {
                    c.join = Join::default();
                }
            }
            Change::Transition {
                index,
                kind,
                frames,
            } => {
                clip(index)?;
                self.clips[index].join = Join { kind, frames };
            }
            Change::Motion {
                index,
                easing,
                blur,
            } => {
                clip(index)?;
                let edit = Arc::make_mut(&mut self.clips[index].edit);
                if let Some(v) = easing {
                    edit.easing = v;
                }
                if let Some(v) = blur {
                    edit.blur = v;
                }
            }
            Change::Speed { index, speed } => {
                clip(index)?;
                ensure!(
                    (0.25..=8.).contains(&speed),
                    "Speed must be between 0.25× and 8×"
                );
                self.clips[index].speed = speed;
            }
            Change::Volume { index, volume } => {
                clip(index)?;
                ensure!(
                    volume == 0. || self.clips[index].has_audio,
                    "This source has no camera audio"
                );
                self.clips[index].volume = volume;
            }
            Change::ClearMusic => self.music = None,
            Change::Music {
                path,
                start,
                offset,
                duration,
                volume,
                fade_in,
                fade_out,
            } => {
                let path = path.canonicalize()?;
                let len = audio::duration(&path)? as f64;
                let offset = offset.unwrap_or(0.);
                let duration = duration.unwrap_or(len - offset);
                ensure!(
                    offset + duration <= len + 0.001,
                    "Music trim exceeds file duration"
                );
                self.music = Some(Music {
                    path,
                    start: start.unwrap_or(0.),
                    offset,
                    duration,
                    volume: volume.unwrap_or(65.),
                    fade_in: fade_in.unwrap_or(0.),
                    fade_out: fade_out.unwrap_or(0.),
                });
            }
            Change::Output {
                format,
                size,
                quality,
                hevc,
                hardware,
            } => {
                let o = &mut self.output;
                o.format = format.unwrap_or(o.format);
                o.size = size.unwrap_or(o.size);
                o.quality = quality.unwrap_or(o.quality);
                o.hevc = hevc.unwrap_or(o.hevc);
                o.hardware = hardware.unwrap_or(o.hardware);
            }
        }
        self.validate()
    }
}
