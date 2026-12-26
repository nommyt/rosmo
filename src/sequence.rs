//! Shared, frame-based sequence model. Ranges in the source are half-open.
//! Split segments share an immutable edit so keyframes and tracking stay in source time.
use crate::{audio, edit::Edit, project};
mod retime;
mod sound;
pub use sound::{AudioClock, AudioSettings};
mod transition;
use anyhow::{Context, Result, ensure};
pub use retime::Ramp;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
pub use transition::CameraTransition;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Cut,
    Dissolve,
    Wipe,
    Dip,
    DipWhite,
    SlideLeft,
    SlideRight,
    Iris,
    WipeRight,
    WipeDown,
    Split,
    Diagonal,
    WhipLeft,
    WhipRight,
    SpinLeft,
    SpinRight,
    ZoomIn,
    ZoomOut,
    Planet,
    Tunnel,
}
impl Kind {
    pub const GRID: [[Self; 4]; 5] = [
        [Self::Cut, Self::Dissolve, Self::Wipe, Self::Dip],
        [
            Self::DipWhite,
            Self::SlideLeft,
            Self::SlideRight,
            Self::Iris,
        ],
        [Self::WipeRight, Self::WipeDown, Self::Split, Self::Diagonal],
        [
            Self::WhipLeft,
            Self::WhipRight,
            Self::SpinLeft,
            Self::SpinRight,
        ],
        [Self::ZoomIn, Self::ZoomOut, Self::Planet, Self::Tunnel],
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Dissolve => "Fade",
            Self::Wipe => "Wipe",
            Self::Dip => "Black",
            Self::DipWhite => "White",
            Self::SlideLeft => "Slide ←",
            Self::SlideRight => "Slide →",
            Self::Iris => "Iris",
            Self::WipeRight => "Right",
            Self::WipeDown => "Down",
            Self::Split => "Split",
            Self::Diagonal => "Slant",
            Self::WhipLeft => "Whip ←",
            Self::WhipRight => "Whip →",
            Self::SpinLeft => "Spin ←",
            Self::SpinRight => "Spin →",
            Self::ZoomIn => "Zoom +",
            Self::ZoomOut => "Zoom −",
            Self::Planet => "Planet",
            Self::Tunnel => "Tunnel",
        }
    }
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
    /// Absolute source frame boundaries and playback rates. Empty uses speed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curve: Vec<(usize, f64)>,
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
    pub fn is_osv(&self) -> bool {
        self.source
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("osv"))
    }

    /// A straight split has no discontinuity in source time. Camera and
    /// grading changes affect rendering but do not interrupt decoding.
    pub(crate) fn continues_into(&self, next: &Self) -> bool {
        self.join.frames == 0
            && self.end == next.start
            && self.source == next.source
            && self.fps == next.fps
            && self.frames == next.frames
            && self.speed == next.speed
            && self.curve == next.curve
    }
    /// The two projections can share a decoder and temporal seam only
    /// when every overlap tick addresses exactly the same source frame.
    /// Limit this to a dense, native-rate grid with no retiming.
    pub(crate) fn shares_overlap(&self, next: &Self, rate: f64) -> bool {
        self.join.frames > 0
            && self.source == next.source
            && self.frames == next.frames
            && self.fps == rate
            && next.fps == rate
            && self.speed == 1.
            && next.speed == 1.
            && self.curve.is_empty()
            && next.curve.is_empty()
            && self.end.checked_sub(self.join.frames) == Some(next.start)
            && self.edit.flow == next.edit.flow
    }
    /// Short forward cuts can remain on the same decoder grid. The audio
    /// compositor still needs exact continuity and the same playback speed.
    pub fn stream_into(&self, next: &Self, rate: f64) -> bool {
        if self.join.frames != 0
            || self.source != next.source
            || self.frames != next.frames
            || self.fps != next.fps
            || self.end > next.start
        {
            return false;
        }
        let stride = self.stride(rate);
        if stride != next.stride(rate) {
            return false;
        }
        let Some(last) = self.len_at(rate).checked_sub(1) else {
            return false;
        };
        let gap = next.source_frame(0, rate) - self.source_frame(last, rate);
        gap <= 5 * stride && gap.is_multiple_of(stride)
    }

    /// First displayed sample at or past the key. At high speeds some
    /// source frames are skipped. Place those keys on the closest sample.
    pub fn local_frame(&self, source: usize, rate: f64) -> usize {
        if self.curve.is_empty() && self.fps == rate && self.speed == 1. {
            return source.clamp(self.start, self.end - 1) - self.start;
        }
        let n = self.len_at(rate);
        let mut lo = 0;
        let mut hi = n;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.source_frame(mid, rate) < source {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo > 0
            && (lo == n
                || self.source_frame(lo - 1, rate).abs_diff(source)
                    < self.source_frame(lo, rate).abs_diff(source))
        {
            lo - 1
        } else {
            lo
        }
    }
    // A key can snap to its nearest sample. A tracking interval needs exact
    // half-open boundaries so retimed, repeated and skipped frames agree.
    pub fn follow_range(&self, rate: f64) -> Option<std::ops::Range<usize>> {
        let track = self.edit.tracking.as_ref()?;
        self.output_range(track.start..track.end, rate)
    }
    pub fn output_range(
        &self,
        source: std::ops::Range<usize>,
        rate: f64,
    ) -> Option<std::ops::Range<usize>> {
        let lower = |frame| {
            let (mut lo, mut hi) = (0, self.len_at(rate));
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if self.source_frame(mid, rate) < frame {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        let range = lower(source.start)..lower(source.end);
        (!range.is_empty()).then_some(range)
    }
    pub fn visible_keys(&self) -> &[(usize, [f32; 4])] {
        let keys = &self.edit.keys;
        &keys[keys.partition_point(|k| k.0 < self.start)..keys.partition_point(|k| k.0 < self.end)]
    }
    // Integer decimation can happen in FFmpeg before raw frames cross
    // the process boundary. Nonuniform cadence stays in the Rust sampler.
    pub(crate) fn stride(&self, rate: f64) -> usize {
        if !self.curve.is_empty() {
            return 1;
        }
        let ratio = self.fps * self.speed / rate;
        if ratio >= 2. && ratio.fract() == 0. && ratio <= 64. {
            ratio as usize
        } else {
            1
        }
    }
    pub fn len_at(&self, rate: f64) -> usize {
        if !self.curve.is_empty() {
            return (self.tick(self.end, rate) - self.tick(self.start, rate)) as usize;
        }
        let at = |n: usize| (n as f64 * rate / (self.fps * self.speed)).round() as usize;
        at(self.end).saturating_sub(at(self.start))
    }
    pub fn source_frame(&self, local: usize, rate: f64) -> usize {
        if !self.curve.is_empty() {
            let tick = self.tick(self.start, rate) + local as f64 + 0.5;
            // A center exactly on a rounded split belongs to its left side.
            let sample = (self.source_at(tick * self.fps / rate) - 1e-7).floor();
            return (sample as usize).clamp(self.start, self.end - 1);
        }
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<AudioClock>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub captions: Vec<crate::captions::Caption>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_captions: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<crate::markers::Marker>,
    pub version: u8,
    pub revision: u64,
    pub fps: f64,
    pub clips: Vec<Segment>,
    pub music: Option<Music>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_music: Vec<Music>,
    pub output: Settings,
}
impl Default for Timeline {
    fn default() -> Self {
        Self {
            version: 1,
            revision: 0,
            fps: 30.,
            clips: vec![],
            captions: vec![],
            hide_captions: false,
            marks: vec![],
            music: None,
            more_music: vec![],
            output: Settings::from_edit(&Edit::new(1)),
        }
    }
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraMove {
    PushIn,
    PullOut,
    PanLeft,
    PanRight,
    TiltUp,
    TiltDown,
    SkyFlipCw,
    SkyFlipCcw,
    RollCw,
    RollCcw,
    OrbitCw,
    OrbitCcw,
}
impl CameraMove {
    pub const GRID: [[(&'static str, Self); 2]; 6] = [
        [("Push in", Self::PushIn), ("Pull out", Self::PullOut)],
        [("Pan left", Self::PanLeft), ("Pan right", Self::PanRight)],
        [("Tilt up", Self::TiltUp), ("Tilt down", Self::TiltDown)],
        [
            ("CW sky flip", Self::SkyFlipCw),
            ("CCW sky flip", Self::SkyFlipCcw),
        ],
        [("CW roll", Self::RollCw), ("CCW roll", Self::RollCcw)],
        [("CW orbit", Self::OrbitCw), ("CCW orbit", Self::OrbitCcw)],
    ];
    // Both clip and sequence editors materialize ordinary, editable keys.
    // Sample long rotations in arcs under 180 degrees so longitude wrapping
    // cannot take a shortcut. Roll is deliberately unwrapped.
    pub fn apply(self, e: &mut Edit, first: usize, last: usize) -> Result<()> {
        use crate::edit::wrap;
        ensure!(
            e.format != 3 && e.tracking.is_none(),
            "Choose a reframed view without a subject track"
        );
        ensure!(
            first < last && !e.keys.iter().any(|k| (first..=last).contains(&k.0)),
            "Choose at least two samples without keys inside the range"
        );
        let mut a = e.at(first);
        let mut b = e.at(last);
        let sign = if matches!(self, Self::SkyFlipCcw | Self::RollCcw | Self::OrbitCcw) {
            -1.
        } else {
            1.
        };
        match self {
            Self::PushIn => b[3] = (b[3] * 0.7).max(2.),
            Self::PullOut => a[3] = (a[3] * 0.7).max(2.),
            Self::PanLeft | Self::PanRight => {
                let delta = if matches!(self, Self::PanLeft) {
                    -30.
                } else {
                    30.
                };
                a[0] = wrap(a[0] - delta);
                b[0] = wrap(b[0] + delta);
            }
            Self::TiltUp => {
                a[1] = -90.;
                b[1] = 0.;
            }
            Self::TiltDown => {
                a[1] = 0.;
                b[1] = -90.;
            }
            Self::RollCw | Self::RollCcw => b[2] = a[2] + sign * 360.,
            Self::SkyFlipCw | Self::SkyFlipCcw | Self::OrbitCw | Self::OrbitCcw => {
                ensure!(
                    last - first >= 4,
                    "Sky flips and orbits require at least five source frames"
                );
                let sky = matches!(self, Self::SkyFlipCw | Self::SkyFlipCcw);
                let count = (last - first).min(12);
                e.easing = 1;
                for i in 0..=count {
                    let frame = first + ((last - first) * i + count / 2) / count;
                    let t = (frame - first) as f32 / (last - first) as f32;
                    let phase = t * t * (3. - 2. * t);
                    let mut v = a;
                    if sky {
                        v[0] = wrap(a[0] + sign * 180. * phase);
                        v[1] = a[1] + (90. - a[1]) * 4. * phase * (1. - phase);
                        v[2] = a[2] + sign * 360. * phase;
                    } else {
                        v[0] = wrap(a[0] + sign * 360. * phase);
                    }
                    e.set_camera(frame, v, true);
                }
                // Generated rotation samples already contain acceleration.
                // Do not inherit an outer curve on each of their small arcs.
                e.connections
                    .retain(|&frame, _| !(first..last).contains(&frame));
                return Ok(());
            }
        }
        e.easing = 0;
        e.set_camera(first, a, true);
        e.set_camera(last, b, true);
        e.connections.remove(&first);
        Ok(())
    }
}

#[derive(Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Caption {
        from: Option<usize>,
        cue: crate::captions::Caption,
    },
    SplitCaption {
        start: usize,
        frame: usize,
    },
    RemoveCaption {
        start: usize,
    },
    CaptionStyle {
        style: crate::captions::Style,
    },
    CaptionVisibility {
        visible: bool,
    },
    ImportSrt {
        path: PathBuf,
        #[serde(default)]
        replace: bool,
        #[serde(default)]
        style: crate::captions::Style,
    },

    Mark {
        index: Option<usize>,
        mark: crate::markers::Mark,
    },
    Highlights {
        index: usize,
        before: usize,
        after: usize,
        color: Option<crate::markers::Color>,
    },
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
    CopyColor {
        index: usize,
        from: usize,
    },
    Grade {
        index: usize,
        exposure: Option<f32>,
        contrast: Option<f32>,
        saturation: Option<f32>,
        warmth: Option<f32>,
        tint: Option<f32>,
        shadows: Option<f32>,
        highlights: Option<f32>,
        strength: Option<f32>,
    },
    Duplicate {
        index: usize,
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
    Follow {
        index: usize,
        settings: project::Follow,
    },
    BakeTrack {
        index: usize,
    },
    CameraEffect {
        index: usize,
        replace: Option<usize>,
        effect: Option<crate::effects::Effect>,
    },
    CameraMove {
        index: usize,
        kind: CameraMove,
    },
    Keyframe {
        index: usize,
        frame: usize,
        camera: Option<[f32; 4]>,
        radius: Option<usize>,
    },
    KeyRange {
        index: usize,
        action: crate::edit::KeyRange,
    },
    MoveKeyframe {
        index: usize,
        frame: usize,
        to: usize,
    },
    RemoveKeyframe {
        index: usize,
        frame: usize,
    },
    Stabilize {
        index: usize,
        level: Option<u8>,
        flow: Option<bool>,
    },
    Bank {
        index: usize,
        strength: f32,
    },
    Connection {
        index: usize,
        frame: usize,
        curve: crate::edit::Curve,
    },
    Motion {
        index: usize,
        easing: Option<u8>,
        blur: Option<u8>,
    },
    SpeedRamp {
        index: usize,
        preset: Option<Ramp>,
        points: Option<Vec<(usize, f64)>>,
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
    AddAudio {
        path: PathBuf,
        settings: Option<AudioSettings>,
    },
    DetachAudio {
        index: usize,
    },
    Audio {
        lane: usize,
        settings: AudioSettings,
    },
    SplitAudio {
        lane: usize,
        frame: usize,
    },
    RemoveAudio {
        lane: usize,
    },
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
        for m in t.music.iter_mut().chain(&mut t.more_music) {
            if m.path.is_relative() {
                m.path = root.join(&m.path);
            }
        }
        t.validate()?;
        Ok(t)
    }
    pub fn save(&mut self, root: &Path) -> Result<()> {
        self.save_action(root, crate::history::Action::Edit("Timeline edit"))
    }
    pub fn save_action(&mut self, root: &Path, action: crate::history::Action<'_>) -> Result<()> {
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
        let mut doc = self.clone();
        for c in &mut doc.clips {
            if let Ok(relative) = c.source.strip_prefix(root) {
                c.source = relative.into();
            }
        }
        for m in doc.music.iter_mut().chain(&mut doc.more_music) {
            if let Ok(relative) = m.path.strip_prefix(root) {
                m.path = relative.into();
            }
        }
        let restoring = matches!(
            action,
            crate::history::Action::Undo | crate::history::Action::Redo
        );
        crate::history::commit(&path, &mut doc, Some(&Self::default()), action)?;
        if restoring {
            *self = Self::open(root)?;
        } else {
            self.revision = doc.revision;
        }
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
        // Absolute cues can sit beyond a shortened timeline. They
        // become visible again when the sequence grows.
        crate::captions::validate(&self.captions)?;
        crate::markers::validate(&self.marks, usize::MAX)?;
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
            c.validate_curve()?;
            c.edit.validate(c.frames)?;
            let n = c.len_at(self.fps);
            ensure!(
                incoming < n
                    && c.join.frames < n - incoming
                    && (c.join.frames == 0) == (c.join.kind == Kind::Cut),
                "Clip {i} is too short for its transitions"
            );
            ensure!(
                self.output.format != 3 || !c.join.kind.camera(),
                "Camera transitions need a reframed output. Replace the transition on clip {i} first."
            );
            incoming = c.join.frames;
        }
        ensure!(
            incoming == 0,
            "The last clip cannot have an outgoing transition"
        );
        ensure!(
            self.music.is_some() || self.more_music.is_empty(),
            "Missing primary audio layer"
        );
        for m in self.audio_layers() {
            m.validate()?;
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
    /// A slow shot can display a source sample for several ticks. Never
    /// skip a dissolve, wipe or dip, even if neither input advances.
    pub fn repeated_sample(&self, a: usize, b: usize) -> bool {
        if self.captions_visible() && self.caption(a) != self.caption(b) {
            return false;
        }
        let (mut start, mut incoming) = (0, 0);
        for c in &self.clips {
            let end = start + c.len_at(self.fps);
            if a < end {
                let solo = start + incoming..end - c.join.frames;
                return solo.contains(&a)
                    && solo.contains(&b)
                    && (!c.curve.is_empty() || c.fps * c.speed < self.fps)
                    && c.source_frame(a - start, self.fps) == c.source_frame(b - start, self.fps);
            }
            incoming = c.join.frames;
            start = end - incoming;
        }
        false
    }
    /// Resolve the preferred clip at a crossfade, otherwise follow the playhead.
    pub fn locate(&self, frame: usize, preferred: usize) -> Option<(usize, usize)> {
        let mut start = 0;
        let mut hit = None;
        for (i, c) in self.clips.iter().enumerate() {
            if frame < start {
                break;
            }
            let end = start + c.len_at(self.fps);
            if frame < end {
                let found = (i, c.source_frame(frame - start, self.fps));
                if i == preferred {
                    return Some(found);
                }
                hit = Some(found);
            }
            start = end - c.join.frames;
        }
        hit
    }
    /// Selection coordinates belong to the output lens. Use source frames for
    /// analysis, including frames skipped by the timeline speed sampler.
    pub fn track_seed(&self, index: usize, frame: usize) -> Result<usize> {
        let part = self.clips.get(index).context("Unknown shot")?;
        let span = self.spans()[index];
        let incoming = index
            .checked_sub(1)
            .map_or(0, |i| self.clips[i].join.frames);
        ensure!(
            (span.start + incoming..span.end - part.join.frames).contains(&frame),
            "Select a frame inside the shot, outside its transitions"
        );
        ensure!(
            self.output.format != 3,
            "Choose a reframed view to track a subject"
        );
        Ok(part.source_frame(frame - span.start, self.fps))
    }
    pub fn track_shot(
        &mut self,
        index: usize,
        frame: usize,
        bounds: [f32; 4],
        model: Option<Arc<crate::extensions::Model>>,
        keep: impl FnMut(usize) -> bool,
    ) -> Result<()> {
        self.track_with(
            index,
            frame,
            crate::track::Tool::Replace,
            crate::track::Selection {
                bounds,
                model,
                search: None,
            },
            keep,
        )
    }
    pub fn track_with(
        &mut self,
        index: usize,
        frame: usize,
        tool: crate::track::Tool,
        selection: crate::track::Selection,
        keep: impl FnMut(usize) -> bool,
    ) -> Result<()> {
        let seed = self.track_seed(index, frame)?;
        let part = &mut self.clips[index];
        let clip = crate::media::Clip::load(&part.source)?;
        ensure!(
            clip.frames == part.frames && (clip.fps - part.fps).abs() < 0.001,
            "Shot timing has changed"
        );
        let mut view = (*part.edit).clone();
        self.output.apply(&mut view);
        let track = tool.run(&clip, &view, part.start..part.end, seed, selection, keep)?;
        ensure!(track.valid(part.frames), "Invalid tracking result");
        tool.install(Arc::make_mut(&mut part.edit), track)?;
        Ok(())
    }
    fn camera_clip(&mut self, index: usize, frame: usize) -> Result<&mut Segment> {
        let c = self
            .clips
            .get_mut(index)
            .context("Invalid camera clip index")?;
        ensure!(
            (c.start..c.end).contains(&frame),
            "Camera key outside segment trim"
        );
        ensure!(
            !c.edit.tracking_at(frame),
            "Choose a manual gap or convert the subject tracks to keys first"
        );
        ensure!(
            self.output.format != 3,
            "Choose a reframed canvas for camera keys"
        );
        Ok(c)
    }
    fn retime(&mut self, index: usize, speed: f64, curve: Vec<(usize, f64)>) -> Result<()> {
        let c = &mut self.clips[index];
        let previous = std::mem::replace(&mut c.curve, curve);
        let constant = std::mem::replace(&mut c.speed, speed);
        if let Err(e) = self.validate() {
            // A shorter shot may no longer fit its transitions.
            self.clips[index].curve = previous;
            self.clips[index].speed = constant;
            return Err(e);
        }
        Ok(())
    }
    pub fn change(&mut self, op: Change) -> Result<()> {
        let clip = |i: usize| -> Result<()> {
            ensure!(i < self.clips.len(), "Invalid clip index {i}");
            Ok(())
        };
        match op {
            Change::Caption { from, cue } => self.set_caption(from, cue)?,
            Change::SplitCaption { start, frame } => self.split_caption(start, frame)?,
            Change::RemoveCaption { start } => self.remove_caption(start)?,
            Change::CaptionStyle { style } => self.style_captions(style)?,
            Change::CaptionVisibility { visible } => self.hide_captions = !visible,
            Change::ImportSrt {
                path,
                replace,
                style,
            } => self.import_srt(&path, replace, style)?,
            Change::Mark { index, mark } => self.mark(index, mark)?,
            Change::Highlights {
                index,
                before,
                after,
                color,
            } => self.keep_highlights(index, before, after, color)?,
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
            Change::CopyColor { index, from } => {
                clip(index)?;
                clip(from)?;
                ensure!(index != from, "Select another shot");
                let source = self.clips[from].edit.clone();
                let e = Arc::make_mut(&mut self.clips[index].edit);
                e.grade = source.grade;
                e.tone = source.tone;
                e.color = source.color;
                e.lut.clone_from(&source.lut);
                e.lut_strength = source.lut_strength;
            }
            Change::Grade {
                index,
                exposure,
                contrast,
                saturation,
                warmth,
                tint,
                shadows,
                highlights,
                strength,
            } => {
                clip(index)?;
                let fields = [
                    exposure, contrast, saturation, warmth, tint, shadows, highlights,
                ];
                ensure!(
                    strength.is_some() || fields.iter().any(Option::is_some),
                    "Choose at least one color control"
                );
                let e = Arc::make_mut(&mut self.clips[index].edit);
                for (dst, v) in e.grade.iter_mut().zip(fields) {
                    if let Some(v) = v {
                        *dst = v;
                    }
                }
                if let Some(v) = strength {
                    e.lut_strength = v;
                }
            }
            Change::Duplicate { index } => {
                clip(index)?;
                // Preserve the outgoing transition to the following shot.
                let copy = self.clips[index].clone();
                self.clips[index].join = Join::default();
                self.clips.insert(index + 1, copy);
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
            Change::Follow { index, settings } => {
                clip(index)?;
                let c = &mut self.clips[index];
                if let Some(f) = settings.split {
                    ensure!(f > c.start && f < c.end, "Split inside shot trim");
                }
                if let Some([a, b]) = settings.bridge {
                    ensure!(a >= c.start && b < c.end, "Bridge outside shot trim");
                }
                settings.apply(Arc::make_mut(&mut c.edit), c.frames)?;
            }
            Change::BakeTrack { index } => {
                clip(index)?;
                let c = &mut self.clips[index];
                ensure!(
                    self.output.format != 3 && c.edit.tracking.is_some(),
                    "Select a tracked shot on a reframed canvas"
                );
                let e = Arc::make_mut(&mut c.edit);
                self.output.apply(e);
                e.bake_track();
            }
            Change::CameraEffect {
                index,
                replace,
                effect,
            } => {
                clip(index)?;
                let c = &mut self.clips[index];
                if let Some(fx) = effect {
                    ensure!(
                        self.output.format != 3,
                        "Choose a reframed canvas for camera effects"
                    );
                    ensure!(
                        fx.start < c.end && fx.end > c.start,
                        "Effect outside the selected shot"
                    );
                }
                Arc::make_mut(&mut c.edit).change_effect(c.frames, replace, effect)?;
            }
            Change::CameraMove { index, kind } => {
                clip(index)?;
                let c = &self.clips[index];
                let first = c.source_frame(0, self.fps);
                let last = c.source_frame(c.len_at(self.fps) - 1, self.fps);
                ensure!(
                    first < last && c.visible_keys().is_empty(),
                    "Use a shot with at least two samples and no camera keys inside the trim"
                );
                let output = self.output;
                let c = self.camera_clip(index, first)?;
                let e = Arc::make_mut(&mut c.edit);
                output.apply(e);
                kind.apply(e, first, last)?;
            }
            Change::Keyframe {
                index,
                frame,
                camera,
                radius,
            } => {
                let output = self.output;
                let c = self.camera_clip(index, frame)?;
                let e = Arc::make_mut(&mut c.edit);
                // Materialize the vertical crop exactly once for this snapshot.
                // The monitor and camera input both use the output lens.
                output.apply(e);
                let cam = camera.unwrap_or_else(|| e.at(frame));
                if let Some(radius) = radius {
                    let (start, end) = (e.start, e.end);
                    let mut trimmed = e.clone();
                    trimmed.start = c.start;
                    trimmed.end = c.end;
                    let mut fixed =
                        crate::view::correction(&trimmed, c.frames, frame, radius, cam)?;
                    fixed.start = start;
                    fixed.end = end;
                    *e = fixed;
                } else {
                    e.set_camera(frame, cam, true);
                }
            }
            Change::RemoveKeyframe { index, frame } => {
                let c = self.camera_clip(index, frame)?;
                ensure!(
                    c.edit.keys.binary_search_by_key(&frame, |k| k.0).is_ok(),
                    "No key at source frame {frame}"
                );
                Arc::make_mut(&mut c.edit).toggle_key(frame);
            }
            Change::KeyRange { index, action } => {
                clip(index)?;
                ensure!(
                    self.output.format != 3,
                    "Choose a reframed canvas for camera keys"
                );
                let c = &mut self.clips[index];
                let mut e = (*c.edit).clone();
                self.output.apply(&mut e);
                e.edit_keys(c.start..c.end, c.fps, action)?;
                c.edit = Arc::new(e);
            }
            Change::MoveKeyframe { index, frame, to } => {
                let c = self.camera_clip(index, frame)?;
                ensure!(
                    c.edit
                        .vacant(frame, c.start..c.end)
                        .is_some_and(|r| r.contains(&to)),
                    "Move the key within the same manual interval"
                );
                let e = Arc::make_mut(&mut c.edit);
                let k = e
                    .keys
                    .binary_search_by_key(&frame, |k| k.0)
                    .ok()
                    .context("No key at source frame")?;
                ensure!(
                    (k == 0 || e.keys[k - 1].0 < to) && e.keys.get(k + 1).is_none_or(|v| v.0 > to),
                    "Cannot cross another camera key"
                );
                e.retime(k, to, c.frames);
            }
            Change::Connection {
                index,
                frame,
                curve,
            } => {
                let c = self.camera_clip(index, frame)?;
                let edit = Arc::make_mut(&mut c.edit);
                ensure!(
                    edit.connection(frame).is_some_and(|m| m.end < c.end),
                    "Choose a pair of keys inside this shot"
                );
                edit.connect(frame, curve)?;
            }
            Change::Stabilize { index, level, flow } => {
                clip(index)?;
                ensure!(level.is_some() || flow.is_some(), "Supply level or flow");
                ensure!(
                    level.is_none_or(|v| v <= 3),
                    "Stabilization level must be 0–3"
                );
                let shot = &mut self.clips[index];
                ensure!(
                    shot.is_osv(),
                    "Stitching and stabilization require an OSV shot"
                );
                if let Some(level) = level
                    && level != shot.edit.level
                {
                    // Ordinary cuts need no file access. A tracked shot needs
                    // the original poses to preserve all subject directions.
                    if shot.edit.tracking.is_some() {
                        let c = crate::media::Clip::load(&shot.source)?;
                        ensure!(
                            c.frames == shot.frames && (c.fps - shot.fps).abs() < 0.001,
                            "Shot timing has changed"
                        );
                        Arc::make_mut(&mut shot.edit).set_level(&c.rig, level);
                    } else {
                        Arc::make_mut(&mut shot.edit).level = level;
                    }
                }
                if let Some(flow) = flow {
                    Arc::make_mut(&mut shot.edit).flow = flow;
                }
            }
            Change::Bank { index, strength } => {
                clip(index)?;
                ensure!(
                    (0.0..=100.).contains(&strength),
                    "Bank must be between 0 and 100"
                );
                Arc::make_mut(&mut self.clips[index].edit).bank = strength;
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
            Change::SpeedRamp {
                index,
                preset,
                points,
            } => {
                clip(index)?;
                let c = &mut self.clips[index];
                let curve = match (preset, points) {
                    (Some(kind), None) => kind.points(c.start, c.end)?,
                    (None, Some(points)) => points,
                    _ => anyhow::bail!("Choose a speed preset or supply points"),
                };
                ensure!(curve.len() >= 2, "A speed curve needs at least two points");
                return self.retime(index, 1., curve);
            }
            Change::Speed { index, speed } => {
                clip(index)?;
                ensure!(
                    (0.25..=8.).contains(&speed),
                    "Speed must be between 0.25× and 8×"
                );
                return self.retime(index, speed, Vec::new());
            }
            Change::Volume { index, volume } => {
                clip(index)?;
                ensure!(
                    volume == 0. || self.clips[index].has_audio,
                    "This source has no camera audio"
                );
                self.clips[index].volume = volume;
            }
            Change::ClearMusic => {
                if self.music.is_some() {
                    self.remove_audio(0)?;
                }
            }
            Change::Music {
                path,
                start,
                offset,
                duration,
                volume,
                fade_in,
                fade_out,
            } => {
                self.music = Some(Music::open(
                    path,
                    AudioSettings {
                        start,
                        offset,
                        duration,
                        volume,
                        fade_in,
                        fade_out,
                        muted: None,
                    },
                )?);
            }
            Change::AddAudio { path, settings } => {
                self.append_audio(Music::open(path, settings.unwrap_or_default())?)
            }
            Change::DetachAudio { index } => self.detach_audio(index)?,
            Change::RemoveAudio { lane } => self.remove_audio(lane)?,
            Change::Audio { lane, settings } => self.edit_audio(lane, settings)?,
            Change::SplitAudio { lane, frame } => self.split_audio(lane, frame)?,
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
