//! Source markers belong to a shot's edit. Sequence markers are absolute
//! output frames, independent of changes to the picture or audio layers.
use crate::sequence::{Join, Segment, Timeline};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{ops::Range, sync::Arc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Color {
    #[default]
    Amber,
    Mint,
    Blue,
    Rose,
    Violet,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub frame: usize,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub color: Color,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    pub frame: usize,
    pub to: Option<usize>,
    pub label: Option<String>,
    pub color: Option<Color>,
    #[serde(default)]
    pub remove: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Position<'a> {
    pub output: usize,
    pub index: Option<usize>,
    #[serde(flatten)]
    pub marker: &'a Marker,
}

fn check_label(label: &str) -> Result<()> {
    ensure!(
        label.chars().count() <= 80 && !label.chars().any(char::is_control),
        "Use a one-line marker name of up to 80 characters"
    );
    Ok(())
}

pub(crate) fn validate(marks: &[Marker], limit: usize) -> Result<()> {
    ensure!(
        marks.windows(2).all(|w| w[0].frame < w[1].frame)
            && marks.last().is_none_or(|m| m.frame < limit),
        "Markers must be unique, in order and within the recording"
    );
    for m in marks {
        check_label(&m.label)?;
    }
    Ok(())
}

impl Mark {
    pub fn apply(self, marks: &mut Vec<Marker>, range: Range<usize>) -> Result<()> {
        let existing = marks.binary_search_by_key(&self.frame, |m| m.frame).ok();
        if self.remove {
            ensure!(
                self.to.is_none() && self.color.is_none() && self.label.is_none(),
                "Remove a marker separately"
            );
            marks.remove(existing.context("No marker at this frame")?);
            return Ok(());
        }
        let frame = self.to.unwrap_or(self.frame);
        ensure!(range.contains(&frame), "Marker outside the editable range");
        ensure!(
            self.to.is_none() || existing.is_some(),
            "Move an existing marker"
        );
        if frame != self.frame {
            ensure!(
                marks.binary_search_by_key(&frame, |m| m.frame).is_err(),
                "Another marker already occupies that frame"
            );
        }
        let old = existing.map(|i| &marks[i]);
        let color = self
            .color
            .or_else(|| old.map(|m| m.color))
            .unwrap_or_default();
        let label = self
            .label
            .unwrap_or_else(|| old.map(|m| m.label.clone()).unwrap_or_default());
        check_label(&label)?;
        if let Some(i) = existing {
            marks.remove(i);
        }
        let insert = marks.partition_point(|m| m.frame < frame);
        marks.insert(
            insert,
            Marker {
                frame,
                color,
                label,
            },
        );
        Ok(())
    }
}

impl Segment {
    pub fn visible_marks(&self) -> &[Marker] {
        let m = &self.edit.marks;
        &m[m.partition_point(|p| p.frame < self.start)..m.partition_point(|p| p.frame < self.end)]
    }

    // Inclusive handles on both sides of the marked source frame. Coalesce
    // touching selects to avoid duplicate samples and unnecessary decoder seeks.
    pub fn highlights(
        &self,
        before: usize,
        after: usize,
        color: Option<Color>,
    ) -> Vec<Range<usize>> {
        let mut ranges: Vec<Range<usize>> = vec![];
        for m in self
            .visible_marks()
            .iter()
            .filter(|m| color.is_none_or(|c| c == m.color))
        {
            let start = m.frame.saturating_sub(before).max(self.start);
            let end = (m.frame + 1).saturating_add(after).min(self.end);
            if let Some(prev) = ranges.last_mut()
                && start <= prev.end
            {
                prev.end = end;
            } else {
                ranges.push(start..end);
            }
        }
        ranges
    }
}

impl Timeline {
    pub fn markers(&self) -> Vec<Position<'_>> {
        let total = self.total();
        let mut all: Vec<_> = self
            .marks
            .iter()
            .take_while(|m| m.frame < total)
            .map(|marker| Position {
                output: marker.frame,
                index: None,
                marker,
            })
            .collect();
        for (i, (clip, span)) in self.clips.iter().zip(self.spans()).enumerate() {
            all.extend(clip.visible_marks().iter().map(|marker| Position {
                output: span.start + clip.local_frame(marker.frame, self.fps),
                index: Some(i),
                marker,
            }));
        }
        all.sort_by_key(|m| m.output);
        all
    }

    pub(crate) fn mark(&mut self, index: Option<usize>, mark: Mark) -> Result<()> {
        if let Some(index) = index {
            let clip = self.clips.get_mut(index).context("Select a shot")?;
            ensure!(
                (clip.start..clip.end).contains(&mark.frame),
                "Marker outside the selected shot"
            );
            mark.apply(
                &mut Arc::make_mut(&mut clip.edit).marks,
                clip.start..clip.end,
            )
        } else {
            let end = self.total();
            mark.apply(&mut self.marks, 0..end)
        }
    }

    pub(crate) fn keep_highlights(
        &mut self,
        index: usize,
        before: usize,
        after: usize,
        color: Option<Color>,
    ) -> Result<()> {
        let original = self.clips.get(index).context("Select a shot")?;
        let ranges = original.highlights(before, after, color);
        ensure!(
            !ranges.is_empty(),
            "Add matching shot markers within the trim first"
        );
        ensure!(
            ranges.len() + self.clips.len() - 1 <= 512,
            "Too many highlight shots"
        );
        let mut next = self.clone();
        let last = ranges.len() - 1;
        let shots = ranges.into_iter().enumerate().map(|(i, r)| {
            let mut cut = original.clone();
            cut.start = r.start;
            cut.end = r.end;
            if i != last {
                cut.join = Join::default();
            }
            cut
        });
        next.clips.splice(index..=index, shots);
        next.validate()?;
        *self = next;
        Ok(())
    }
}

#[test]
fn collisions_and_invalid_names_leave_both_markers_intact() {
    let mut v = vec![];
    for frame in [5, 0, 8] {
        Mark {
            frame,
            ..Default::default()
        }
        .apply(&mut v, 0..10)
        .unwrap();
    }
    let snapshot = v.clone();
    for bad in [
        Mark {
            frame: 0,
            to: Some(5),
            ..Default::default()
        },
        Mark {
            frame: 5,
            to: Some(10),
            ..Default::default()
        },
        Mark {
            frame: 8,
            label: Some("bad\nname".into()),
            ..Default::default()
        },
        Mark {
            frame: 8,
            label: Some("é".repeat(81)),
            ..Default::default()
        },
        Mark {
            frame: 7,
            remove: true,
            ..Default::default()
        },
    ] {
        assert!(bad.apply(&mut v, 0..10).is_err());
        assert_eq!(v, snapshot);
    }
}
