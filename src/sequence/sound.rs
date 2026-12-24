//! Independent audio clips. Lane zero is stored in the original music slot
//! so opening an old sequence requires no migration or history rewrite.
use super::*;

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSettings {
    pub start: Option<f64>,
    pub offset: Option<f64>,
    pub duration: Option<f64>,
    pub volume: Option<f64>,
    pub fade_in: Option<f64>,
    pub fade_out: Option<f64>,
    pub muted: Option<bool>,
}

/// A frozen mapping from presentation seconds to the camera's source frames.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioClock {
    fps: f64,
    frames: usize,
    speed: f64,
    output_fps: f64,
    cut: [usize; 2],
    curve: Vec<(usize, f64)>,
}

impl Music {
    pub(super) fn open(path: PathBuf, s: AudioSettings) -> Result<Self> {
        let path = path.canonicalize()?;
        let length = audio::duration(&path)? as f64;
        let offset = s.offset.unwrap_or_default();
        let m = Self {
            path,
            clock: None,
            muted: s.muted.unwrap_or_default(),
            start: s.start.unwrap_or_default(),
            offset,
            duration: s.duration.unwrap_or(length - offset),
            volume: s.volume.unwrap_or(65.),
            fade_in: s.fade_in.unwrap_or_default(),
            fade_out: s.fade_out.unwrap_or_default(),
        };
        ensure!(
            m.offset + m.duration <= length + 0.001,
            "Music trim exceeds file duration"
        );
        m.validate()?;
        Ok(m)
    }
    pub fn audible(&self, from: f64, end: f64) -> bool {
        !self.muted && self.volume > 0. && self.start < end && self.start + self.duration > from
    }
    pub(crate) fn rate(&self) -> f64 {
        self.clock.as_ref().map_or(1., |c| c.speed)
    }
    // Preserve the exact source cut for the time stretcher. Reading even
    // a little past it changes the last overlap window before a hard cut.
    pub(crate) fn ramp_window(&self) -> Option<(Segment, f64)> {
        let mut part = self.ramp()?;
        let c = self.clock.as_ref()?;
        [part.start, part.end] = c.cut;
        let origin = (part.elapsed(part.start as f64) - part.elapsed(0.)) / part.fps;
        let shift = self.offset - origin;
        if shift + self.duration > part.len_at(c.output_fps) as f64 / c.output_fps + 1e-6 {
            part.end = c.frames;
        }
        Some((part, shift))
    }
    fn ramp(&self) -> Option<Segment> {
        let c = self.clock.as_ref().filter(|c| !c.curve.is_empty())?;
        Some(Segment {
            source: self.path.clone(),
            frames: c.frames,
            fps: c.fps,
            speed: c.speed,
            curve: c.curve.clone(),
            start: 0,
            end: c.frames,
            edit: Arc::new(Edit::new(c.frames)),
            has_audio: true,
            volume: self.volume as f32,
            join: Join::default(),
        })
    }
    fn length(&self) -> Result<f64> {
        Ok(if let Some(c) = self.ramp() {
            (c.elapsed(c.frames as f64) - c.elapsed(0.)) / c.fps
        } else if let Some(c) = &self.clock {
            c.frames as f64 / (c.fps * c.speed)
        } else {
            audio::duration(&self.path)? as f64
        })
    }
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            [
                self.start,
                self.offset,
                self.duration,
                self.fade_in,
                self.fade_out
            ]
            .iter()
            .all(|n| (0.0..=86400.).contains(n))
                && self.duration >= 0.001
                && self.fade_in + self.fade_out <= self.duration + 1e-6
                && (0.0..=200.).contains(&self.volume),
            "Invalid audio range, fades or volume"
        );
        if let Some(c) = &self.clock {
            ensure!(
                (1..=1_000_000_000).contains(&c.frames)
                    && (1.0..=240.).contains(&c.fps)
                    && c.cut[0] < c.cut[1]
                    && c.cut[1] <= c.frames
                    && (1.0..=240.).contains(&c.output_fps)
                    && (0.25..=8.).contains(&c.speed),
                "Invalid audio clock"
            );
            if let Some(part) = self.ramp() {
                part.validate_curve()?;
            }
            // Rounding the original cut boundaries to output frames can add one frame.
            let length = self.length()?;
            ensure!(
                self.offset < length && self.offset + self.duration <= length + 1. / c.output_fps,
                "Detached audio exceeds its source"
            );
        }
        Ok(())
    }
}
impl Timeline {
    pub fn audio_layers(&self) -> impl Iterator<Item = &Music> {
        self.music.iter().chain(&self.more_music)
    }
    pub fn layer(&self, lane: usize) -> Option<&Music> {
        if lane == 0 {
            self.music.as_ref()
        } else {
            self.more_music.get(lane - 1)
        }
    }
    pub(super) fn append_audio(&mut self, m: Music) {
        if self.music.is_none() {
            self.music = Some(m)
        } else {
            self.more_music.push(m)
        }
    }
    pub(super) fn remove_audio(&mut self, lane: usize) -> Result<()> {
        ensure!(self.layer(lane).is_some(), "Missing audio layer");
        if lane == 0 {
            self.music = if self.more_music.is_empty() {
                None
            } else {
                Some(self.more_music.remove(0))
            }
        } else {
            self.more_music.remove(lane - 1);
        }
        Ok(())
    }
    pub(super) fn detach_audio(&mut self, index: usize) -> Result<()> {
        let c = self.clips.get(index).context("Missing clip")?;
        ensure!(
            c.has_audio && c.volume > 0.,
            "Clip has no audible camera sound"
        );
        let secs = |n: usize| n as f64 / self.fps;
        let m = Music {
            path: c.source.clone(),
            volume: c.volume as f64,
            muted: false,
            clock: Some(AudioClock {
                fps: c.fps,
                frames: c.frames,
                speed: c.speed,
                output_fps: self.fps,
                cut: [c.start, c.end],
                curve: c.curve.clone(),
            }),
            offset: (c.elapsed(c.start as f64) - c.elapsed(0.)) / c.fps,
            start: secs(self.spans()[index].start),
            duration: secs(c.len_at(self.fps)),
            fade_in: if index > 0 {
                secs(self.clips[index - 1].join.frames)
            } else {
                0.
            },
            fade_out: secs(c.join.frames),
        };
        m.validate()?;
        self.append_audio(m);
        self.clips[index].volume = 0.;
        Ok(())
    }
    fn audio_mut(&mut self, lane: usize) -> Result<&mut Music> {
        self.music
            .iter_mut()
            .chain(&mut self.more_music)
            .nth(lane)
            .context("Missing audio layer")
    }
    pub(super) fn edit_audio(&mut self, lane: usize, s: AudioSettings) -> Result<()> {
        let old = self.audio_mut(lane)?;
        let mut m = old.clone();
        m.start = s.start.unwrap_or(m.start);
        m.offset = s.offset.unwrap_or(m.offset);
        m.duration = s.duration.unwrap_or(m.duration);
        m.volume = s.volume.unwrap_or(m.volume);
        m.muted = s.muted.unwrap_or(m.muted);
        m.fade_in = s.fade_in.unwrap_or(m.fade_in.min(m.duration));
        m.fade_out = s.fade_out.unwrap_or(m.fade_out.min(m.duration - m.fade_in));
        m.validate()?;
        if m.offset + m.duration > old.offset + old.duration + 1e-6 {
            ensure!(
                m.offset + m.duration <= m.length()? + 0.001,
                "Audio trim exceeds file duration"
            );
        }
        *old = m;
        Ok(())
    }
    pub(super) fn split_audio(&mut self, lane: usize, frame: usize) -> Result<()> {
        let at = frame as f64 / self.fps;
        let old = self.audio_mut(lane)?;
        let mut left = old.clone();
        let mut right = old.clone();
        left.duration = at - old.start;
        left.fade_out = 0.;
        right.duration -= left.duration;
        right.offset += left.duration;
        right.start = at;
        right.fade_in = 0.;
        ensure!(
            left.duration >= 0.001
                && right.duration >= 0.001
                && left.duration >= left.fade_in
                && right.duration >= right.fade_out,
            "Split inside the audio clip, outside its fades"
        );
        left.validate()?;
        right.validate()?;
        *old = left;
        self.append_audio(right);
        Ok(())
    }
}
