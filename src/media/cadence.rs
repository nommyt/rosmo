//! Select irregular samples after FFmpeg's FPS normalization, before
//! transporting full-resolution pixels. The same list indexes rewind and
//! forward reads. The tail stays dense for adjacent shots and long clips.
use crate::sequence::Segment;

#[derive(Default)]
pub(super) struct Schedule {
    frames: Vec<usize>,
    filter: String,
}

impl Schedule {
    pub(super) fn plan(part: &Segment, first: usize, rate: f64) -> Self {
        if (part.curve.is_empty() && part.fps * part.speed <= rate)
            || std::env::var_os("ROSMO_DENSE_DECODE").is_some()
        {
            return Self::default();
        }
        let start = part.local_frame(first, rate);
        let samples = (start..part.len_at(rate))
            .take(32768)
            .map(|i| part.source_frame(i, rate));
        Self::build(first, samples)
    }

    // Combine arithmetic runs. A balanced expression avoids deep FFmpeg
    // evaluation stacks and tests only log₂(runs) conditions per frame.
    fn build(first: usize, samples: impl Iterator<Item = usize>) -> Self {
        let mut frames = Vec::new();
        let mut runs = Vec::new();
        let mut begin = 0;
        for f in samples {
            let n = frames.len();
            if n > 0 && frames[n - 1] == f {
                continue;
            }
            if n >= begin + 2 && f - frames[n - 1] != frames[n - 1] - frames[n - 2] {
                runs.push((begin, n));
                begin = n;
                if runs.len() == 512 {
                    break;
                }
            }
            frames.push(f);
        }
        let Some(&last) = frames.last() else {
            return Self::default();
        };
        let distance = last - first + 1;
        if frames[0] != first || distance < frames.len() + 4 || frames.len() * 10 > distance * 9 {
            return Self::default();
        }
        if frames.len() > begin {
            runs.push((begin, frames.len()));
        }
        fn tree(runs: &[(usize, usize)], frames: &[usize], first: usize) -> String {
            if let &[(a, b)] = runs {
                let lo = frames[a] - first;
                let hi = frames[b - 1] - first;
                let step = hi.saturating_sub(lo) / (b - a - 1).max(1);
                return match step {
                    0 => format!("eq(n,{lo})"),
                    1 => format!("gte(n,{lo})"),
                    _ => format!("gte(n,{lo})*not(mod(n-{lo},{step}))"),
                };
            }
            let (left, right) = runs.split_at(runs.len() / 2);
            let boundary = frames[left.last().unwrap().1 - 1] - first;
            format!(
                "if(lte(n,{boundary}),{},{})",
                tree(left, frames, first),
                tree(right, frames, first)
            )
        }
        let filter = format!(
            "select='if(gt(n,{}),1,{})',",
            last - first,
            tree(&runs, &frames, first)
        );
        Self { frames, filter }
    }
    pub(super) fn filter(&self) -> &str {
        &self.filter
    }
    pub(super) fn position(&self, source: usize) -> Option<usize> {
        let Some(&last) = self.frames.last() else {
            return Some(source);
        };
        let start = self.frames[0];
        if source >= last {
            return Some(start + self.frames.len() - 1 + (source - last));
        }
        self.frames.binary_search(&source).ok().map(|i| start + i)
    }
}

#[test]
fn omitted_samples_are_never_displayed() {
    let s = Schedule::build(10, [10, 10, 11, 12, 15, 19, 23, 24, 25, 27, 33].into_iter());
    assert_eq!(s.position(9), None);
    assert_eq!(s.position(10), Some(10));
    assert_eq!(s.position(14), None);
    assert_eq!(s.position(15), Some(13));
    assert_eq!(s.position(33), Some(19));
    assert_eq!(s.position(34), Some(20));
    assert_eq!(Schedule::build(10, 10..100).filter(), "");
}

#[test]
#[ignore = "Requires ROSMO_TEST_CLIP"]
fn scheduled_matches_dense_both_lenses() -> anyhow::Result<()> {
    use super::{Clip, Decoder, Edit};
    let clip = Clip::load(&std::path::PathBuf::from(
        std::env::var_os("ROSMO_TEST_CLIP").unwrap(),
    ))?;
    let picks = [3, 4, 5, 9, 11, 13, 14, 15, 19, 23, 25, 26, 28];
    let plan = Schedule::build(3, picks.into_iter());
    assert!(!plan.filter().is_empty());
    let mut selected = Decoder::scheduled(&clip, 3, true, false, false, 1, plan)?.with_rewind();
    let mut full = Decoder::monitor(&clip, 3)?;
    let e = Edit::new(clip.frames);
    for f in picks.into_iter().chain([29, 30]) {
        assert!(selected.can_display(f));
        full.advance(f)?;
        selected.advance(f)?;
        assert!(
            full.frame.data == selected.frame.data && full.frame.right == selected.frame.right,
            "source frame {f}"
        );
        let dims = (324, 182);
        assert!(
            full.display(&clip, f, &e, None, dims)?
                == selected.display(&clip, f, &e, None, dims)?,
            "monitor at {f}"
        );
        if f == 9 && selected.retain > 0 {
            assert!(selected.can_display(5));
            assert!(!selected.can_display(8));
            selected.display(&clip, 5, &e, None, dims)?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires FFmpeg"]
fn bounded_schedule_filter_matches_indices() -> anyhow::Result<()> {
    let picks = (0..2000).map(|i| i * 4 + i % 3);
    let plan = Schedule::build(0, picks);
    let expected: Vec<_> = (0..8200).filter(|&i| plan.position(i).is_some()).collect();
    let out = super::tool("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=16x16:r=100:d=82",
            "-vf",
            &format!("{}null", plan.filter()),
            "-fps_mode",
            "passthrough",
            "-f",
            "framecrc",
            "-",
        ])
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pts = std::str::from_utf8(&out.stdout)?
        .lines()
        .filter(|s| !s.starts_with('#'))
        .map(|s| {
            s.split(',')
                .nth(2)
                .unwrap()
                .trim()
                .parse::<usize>()
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(pts.len(), expected.len());
    assert!(pts == expected);
    Ok(())
}
