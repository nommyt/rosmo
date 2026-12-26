//! Output-clock subtitle cues. Frame ranges are half-open and may cross shots.
use crate::sequence::Timeline;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::Path,
};
mod raster;
pub(crate) use raster::{Cache, Writer};

#[derive(Serialize, Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    #[default]
    Box,
    Outline,
    Yellow,
    Title,
    Mono,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    pub look: Look,
    /// Em size as a percentage of the shorter side.
    pub size: u8,
    /// Vertical center as a percentage of canvas height.
    pub y: u8,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            look: Look::Box,
            size: 5,
            y: 80,
        }
    }
}
impl Style {
    fn validate(self) -> Result<()> {
        ensure!(
            (3..=12).contains(&self.size) && (5..=95).contains(&self.y),
            "Use size 3–12 and y 5–95"
        );
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Caption {
    pub start: usize,
    pub end: usize,
    pub text: String,
    #[serde(default)]
    pub style: Style,
}

const MAX: usize = 10_000;
pub(crate) fn validate(cues: &[Caption]) -> Result<()> {
    ensure!(cues.len() <= MAX, "At most {MAX} captions");
    let mut last = 0;
    for c in cues {
        ensure!(
            last <= c.start,
            "Overlapping or unordered captions at frame {}",
            c.start
        );
        ensure!(
            c.start < c.end && c.end <= 1_000_000_000_000,
            "Invalid caption range"
        );
        ensure!(
            !c.text.is_empty()
                && c.text.chars().count() <= 400
                && !c.text.ends_with('\n')
                && c.text.lines().count() <= 6
                && c.text.lines().all(|s| !s.trim().is_empty())
                && c.text.chars().all(|ch| ch == '\n' || !ch.is_control()),
            "Use 1–400 characters and up to six nonempty lines per caption"
        );
        c.style.validate()?;
        last = c.end;
    }
    Ok(())
}

impl Timeline {
    /// A spherical export has no fixed screen plane. Keep its text in the SRT.
    pub fn captions_visible(&self) -> bool {
        !self.hide_captions && self.output.format != 3
    }

    pub fn caption(&self, frame: usize) -> Option<&Caption> {
        let i = self.captions.partition_point(|c| c.end <= frame);
        self.captions.get(i).filter(|c| c.start <= frame)
    }
    pub(crate) fn split_caption(&mut self, start: usize, frame: usize) -> Result<()> {
        let i = self
            .captions
            .binary_search_by_key(&start, |c| c.start)
            .ok()
            .context("Caption not found")?;
        ensure!(self.captions.len() < MAX, "Too many captions");
        ensure!(
            start < frame && frame < self.captions[i].end && frame < self.total(),
            "Place the playhead inside the caption"
        );
        let mut right = self.captions[i].clone();
        right.start = frame;
        self.captions[i].end = frame;
        self.captions.insert(i + 1, right);
        Ok(())
    }
    pub(crate) fn remove_caption(&mut self, start: usize) -> Result<()> {
        let i = self
            .captions
            .binary_search_by_key(&start, |c| c.start)
            .ok()
            .context("Caption not found")?;
        self.captions.remove(i);
        Ok(())
    }
    pub(crate) fn set_caption(&mut self, from: Option<usize>, cue: Caption) -> Result<()> {
        validate(std::slice::from_ref(&cue))?;
        let old = from
            .map(|f| {
                self.captions
                    .binary_search_by_key(&f, |c| c.start)
                    .ok()
                    .context("Caption not found")
            })
            .transpose()?;
        ensure!(cue.end <= self.total(), "Caption ends outside sequence");
        ensure!(
            old.is_some() || self.captions.len() < MAX,
            "Too many captions"
        );
        let i = self.captions.partition_point(|c| c.end <= cue.start);
        ensure!(
            self.captions
                .iter()
                .enumerate()
                .skip(i)
                .take_while(|(_, c)| c.start < cue.end)
                .all(|(j, _)| Some(j) == old),
            "Caption overlaps another cue"
        );
        if let Some(i) = old {
            self.captions.remove(i);
        }
        let at = self.captions.partition_point(|c| c.start < cue.start);
        self.captions.insert(at, cue);
        Ok(())
    }
    pub(crate) fn style_captions(&mut self, style: Style) -> Result<()> {
        style.validate()?;
        ensure!(!self.captions.is_empty(), "Add a caption first");
        for c in &mut self.captions {
            c.style = style;
        }
        Ok(())
    }
    pub(crate) fn import_srt(&mut self, path: &Path, replace: bool, style: Style) -> Result<()> {
        let mut text = String::new();
        std::fs::File::open(path)?
            .take(4_000_001)
            .read_to_string(&mut text)
            .context("Use UTF-8 SRT")?;
        ensure!(text.len() <= 4_000_000, "SRT exceeds 4 MB");
        let mut cues = parse(&text, self.fps, style)?;
        ensure!(
            cues.iter().all(|c| c.end <= self.total()),
            "Subtitle outside the timeline"
        );
        if !replace {
            cues.extend(self.captions.iter().cloned());
        }
        cues.sort_by_key(|c| c.start);
        validate(&cues)?;
        self.captions = cues;
        Ok(())
    }
    pub fn write_srt(&self, path: &Path) -> Result<usize> {
        self.validate()?;
        let total = self.total();
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().context("Choose an SRT file")?)?;
        let mut count = 0;
        for c in self.captions.iter().take_while(|c| c.start < total) {
            count += 1;
            writeln!(
                file,
                "{count}\n{} --> {}\n{}\n",
                stamp(c.start, self.fps),
                stamp(c.end.min(total), self.fps),
                c.text
            )?;
        }
        ensure!(count > 0, "No captions within this sequence");
        file.as_file().sync_all()?;
        file.persist_noclobber(path)
            .context("Choose a new SRT filename")?;
        Ok(count)
    }
}
fn stamp(f: usize, fps: f64) -> String {
    let ms = (f as f64 * 1000. / fps).round() as u64;
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3600000,
        ms / 60000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}
fn time(value: &str, fps: f64) -> Result<usize> {
    let (clock, frac) = value
        .trim()
        .rsplit_once([',', '.'])
        .context("Expected HH:MM:SS,mmm")?;
    let parts: Vec<_> = clock.split(':').collect();
    ensure!(
        parts.len() == 3
            && (1..=9).contains(&parts[0].len())
            && parts[1].len() == 2
            && parts[2].len() == 2
            && frac.len() == 3
            && parts
                .iter()
                .copied()
                .chain([frac])
                .all(|s| s.bytes().all(|b| b.is_ascii_digit())),
        "Invalid SRT time"
    );
    let (h, m, s, ms) = (
        parts[0].parse::<u64>()?,
        parts[1].parse::<u64>()?,
        parts[2].parse::<u64>()?,
        frac.parse::<u64>()?,
    );
    ensure!(m < 60 && s < 60, "Invalid minutes or seconds");
    Ok(((((h * 60 + m) * 60 + s) * 1000 + ms) as f64 * fps / 1000.).round() as usize)
}
fn parse(source: &str, fps: f64, style: Style) -> Result<Vec<Caption>> {
    let clean = source
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut lines = clean.lines();
    let mut cues = Vec::new();
    while let Some(first) = lines.find(|l| !l.trim().is_empty()) {
        let times = if first.trim().bytes().all(|b| b.is_ascii_digit()) {
            lines.next().context("Missing SRT time range")?
        } else {
            first
        };
        let (a, b) = times
            .split_once("-->")
            .context("Expected an SRT time range")?;
        let text = lines
            .by_ref()
            .take_while(|s| !s.trim().is_empty())
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("\n");
        ensure!(cues.len() < MAX, "Too many captions");
        cues.push(Caption {
            start: time(a, fps)?,
            end: time(b, fps)?,
            text,
            style,
        });
    }
    ensure!(!cues.is_empty(), "No SRT captions");
    Ok(cues)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractional_frame_clock_roundtrips_long_and_short_cues() {
        for fps in [24000. / 1001., 30000. / 1001., 60., 120., 240.] {
            for f in [0, 1, 2, 29, 59, 173, 100_000, 1_234_567] {
                assert_eq!(time(&stamp(f, fps), fps).unwrap(), f);
            }
        }
        let cues=parse("\u{feff}1\r\n00:00:00,100 --> 00:00:01.000\r\nLift • 2\r\n雪\r\n\r\n2\r\n00:00:01,000 --> 00:00:02,000\r\nGlide\r\n",30.,Style::default()).unwrap();
        assert_eq!(cues[0].text, "Lift • 2\n雪");
        assert_eq!((cues[0].start, cues[0].end, cues[1].start), (3, 30, 30));
        validate(&cues).unwrap();
    }
    #[test]
    fn reject_bad_ranges_and_empty_text() {
        for s in [
            "",
            "-1:00:00,000",
            "00:60:00,000",
            "00:00:00.1000",
            "00:00:59,NaN",
            "00:00:61.250",
        ] {
            assert!(time(s, 30.).is_err());
        }
        let mut cue = Caption {
            start: 0,
            end: 1,
            text: "Lift".into(),
            style: Style::default(),
        };
        for s in ["", "\n", "   ", "one\n\ntwo", "a\0b"] {
            cue.text = s.into();
            assert!(validate(std::slice::from_ref(&cue)).is_err());
        }
        cue.text = "Lift".into();
        assert!(validate(&[cue.clone(), cue.clone()]).is_err());
        cue.end = 0;
        assert!(validate(&[cue]).is_err());
    }
}
