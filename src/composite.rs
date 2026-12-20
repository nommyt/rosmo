//! Preview and export decode only the active clips and share transition math.
use crate::{
    audio,
    color::Lut,
    edit::Edit,
    media::{self, Clip, Decoder, Process},
    sequence::{Kind, Segment, Settings, Span, Timeline},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
};

struct Reader {
    index: usize,
    clip: Arc<Clip>,
    decoder: Decoder,
    lut: Option<Arc<Lut>>,
    edit: Edit,
}
fn open(c: &Clip, f: usize, deep: bool) -> Result<Decoder> {
    if deep {
        Decoder::new(c, f, true)
    } else {
        Decoder::playback(c, f)
    }
}
impl Reader {
    fn new(index: usize, part: &Segment, f: usize, output: Settings, deep: bool) -> Result<Self> {
        let c =
            Clip::load(&part.source).with_context(|| format!("Open {}", part.source.display()))?;
        ensure!(
            part.frames == c.frames && (c.fps - part.fps).abs() < 0.001,
            "Source changed since insertion"
        );
        let mut edit = (*part.edit).clone();
        output.apply(&mut edit);
        let lut = edit.lut.as_deref().map(Lut::read).transpose()?;
        Ok(Self {
            index,
            decoder: open(&c, f, deep)?,
            clip: c,
            lut,
            edit,
        })
    }
}
#[derive(Default)]
pub struct Mixer {
    readers: Vec<Reader>,
    next: Option<(usize, std::thread::JoinHandle<Result<Reader>>)>,
    previous: Option<usize>,
    deep: bool,
}
impl Mixer {
    fn render(
        &mut self,
        t: &Timeline,
        i: usize,
        f: usize,
        dims: (usize, usize),
    ) -> Result<Vec<u8>> {
        let part = &t.clips[i];
        let f = part.source_frame(f, t.fps);
        let mut r = if let Some(n) = self.readers.iter().position(|r| r.index == i) {
            self.readers.remove(n)
        } else if self.next.as_ref().is_some_and(|(index, _)| *index == i) {
            self.next
                .take()
                .unwrap()
                .1
                .join()
                .map_err(|_| anyhow::anyhow!("Clip preparation failed"))??
        } else {
            Reader::new(i, part, f, t.output, self.deep)?
        };
        if !r.decoder.can_display(f) {
            r.decoder = open(&r.clip, f, self.deep)?;
        }
        let result = r
            .decoder
            .display(&r.clip, f, &r.edit, r.lut.as_deref(), dims);
        self.readers.push(r);
        result
    }
    /// Use one mixer per immutable timeline snapshot.
    pub fn frame(&mut self, t: &Timeline, f: usize, dims: (usize, usize)) -> Result<Vec<u8>> {
        let spans = t.spans();
        let i = spans.partition_point(|s| s.end <= f);
        ensure!(i < spans.len(), "Frame outside timeline");
        let incoming = spans.get(i + 1).filter(|next| next.start <= f);
        self.readers
            .retain(|r| r.index == i || (r.index == i + 1 && incoming.is_some()));
        // During sequential playback, start the next seek before the join.
        // A scrub does not launch speculative decodes.
        if self
            .next
            .as_ref()
            .is_some_and(|(n, _)| *n < i || *n > i + 1)
        {
            self.next = None;
        }
        if let Some(p) = spans.get(i + 1)
            && incoming.is_none()
            && self.next.is_none()
            && self.previous.is_some_and(|last| f > last && f - last <= 4)
            && p.start - f <= (t.fps * 1.25).ceil() as usize
        {
            let part = t.clips[i + 1].clone();
            let frame = part.source_frame(0, t.fps);
            let (output, deep) = (t.output, self.deep);
            self.next = Some((
                i + 1,
                std::thread::spawn(move || {
                    let mut r = Reader::new(i + 1, &part, frame, output, deep)?;
                    r.decoder.advance(frame)?;
                    Ok(r)
                }),
            ));
        }
        self.previous = Some(f);
        let mut a = self.render(t, i, f - spans[i].start, dims)?;
        if let Some(next) = incoming {
            let local = f - next.start;
            let b = self.render(t, i + 1, local, dims)?;
            let join = t.clips[i].join;
            let mix = (local as f32 + 1.) / (join.frames as f32 + 1.);
            blend(&mut a, &b, dims.0, self.deep, join.kind, mix);
        }
        Ok(a)
    }
}
fn blend(a: &mut [u8], b: &[u8], w: usize, deep: bool, kind: Kind, mix: f32) {
    let stride = if deep { 6 } else { 4 };
    a.par_chunks_exact_mut(w * stride)
        .zip(b.par_chunks_exact(w * stride))
        .for_each(|(row, right)| {
            if kind == Kind::Wipe {
                let n = (mix * w as f32).round() as usize * stride;
                row[..n].copy_from_slice(&right[..n]);
                return;
            }
            let (x, y) = if kind == Kind::Dip {
                ((1. - 2. * mix).max(0.), (2. * mix - 1.).max(0.))
            } else {
                (1. - mix, mix)
            };
            if deep {
                for (p, q) in row
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(right.as_chunks::<2>().0)
                {
                    let z = u16::from_le_bytes(*p) as f32 * x + u16::from_le_bytes(*q) as f32 * y;
                    *p = ((z + 0.5) as u16).to_le_bytes();
                }
            } else {
                for (p, q) in row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(right.as_chunks::<4>().0)
                {
                    for j in 0..3 {
                        p[j] = (p[j] as f32 * x + q[j] as f32 * y + 0.5) as u8;
                    }
                }
            }
        })
}
struct AudioPart<'a> {
    path: &'a Path,
    offset: f64,
    start: f64,
    duration: f64,
    gain: f64,
    fade_in: f64,
    fade_out: f64,
}
impl Timeline {
    fn audio_graph(&self, cmd: &mut Command, preview: Option<usize>) -> Result<bool> {
        let mut filters = vec![];
        let mut inputs = String::new();
        let mut n = 0;
        let base = if preview.is_some() { 0 } else { 1 };
        let secs = |f: usize| f as f64 / self.fps;
        let from = secs(preview.unwrap_or(0));
        let end = secs(self.total());
        let mut add = |a: AudioPart<'_>| -> Result<()> {
            let skip = (from - a.start).max(0.);
            let take = (a.duration - skip).min(end - a.start - skip);
            if take <= 0. || a.gain <= 0. {
                return Ok(());
            }
            ensure!(a.path.is_file(), "Missing audio file {}", a.path.display());
            cmd.args([
                "-ss",
                &(a.offset + skip).to_string(),
                "-t",
                &take.to_string(),
                "-i",
            ])
            .arg(a.path);
            let delay = ((a.start - from).max(0.) * 48000.).round() as u64;
            let mut chain = format!(
                "[{}:a:0]aresample=48000,aformat=channel_layouts=stereo,asetpts=PTS-STARTPTS+{skip}/TB,volume={}",
                base + n,
                a.gain / 100.
            );
            if a.fade_in > 0. {
                chain += &format!(",afade=t=in:d={}", a.fade_in);
            }
            if a.fade_out > 0. {
                chain += &format!(
                    ",afade=t=out:st={}:d={}",
                    (a.duration - a.fade_out).max(0.),
                    a.fade_out
                );
            }
            filters.push(format!(
                "{chain},asetpts=PTS-STARTPTS,adelay={delay}S:all=1[m{n}]"
            ));
            inputs += &format!("[m{n}]");
            n += 1;
            Ok(())
        };
        let mut previous = 0;
        for (c, Span { start, end }) in self.clips.iter().zip(self.spans()) {
            if c.volume > 0. {
                add(AudioPart {
                    path: &c.source,
                    offset: c.start as f64 / c.fps,
                    start: secs(start),
                    duration: secs(end - start),
                    gain: c.volume as f64,
                    fade_in: secs(previous),
                    fade_out: secs(c.join.frames),
                })?;
            }
            previous = c.join.frames;
        }
        if let Some(m) = &self.music {
            add(AudioPart {
                path: &m.path,
                offset: m.offset,
                start: m.start,
                duration: m.duration,
                gain: m.volume,
                fade_in: m.fade_in,
                fade_out: m.fade_out,
            })?;
        }
        if preview.is_none() {
            cmd.args(["-map", "0:v:0"]);
        }
        if n == 0 {
            return Ok(false);
        }
        filters.push(format!("{inputs}amix=inputs={n}:duration=longest:normalize=0,alimiter=limit=0.97:latency=1,apad,atrim=duration={}[mix]",end-from));
        cmd.args([
            "-filter_complex",
            &filters.join(";"),
            "-map",
            "[mix]",
            "-ac",
            "2",
            "-ar",
            "48000",
        ]);
        Ok(true)
    }
    pub fn listen(&self, from: usize) -> Result<Vec<Process>> {
        let mut cmd = media::tool("ffmpeg");
        cmd.args(["-v", "error", "-nostdin"]);
        if self.audio_graph(&mut cmd, Some(from))? {
            audio::play(cmd)
        } else {
            Ok(vec![])
        }
    }
    pub fn still(&self, f: usize, out: &Path) -> Result<()> {
        self.validate()?;
        let dims = self.output.edit().dimensions(false);
        let mut mixer = Mixer {
            deep: true,
            ..Default::default()
        };
        let mut bytes = mixer.frame(self, f, dims)?;
        for ch in bytes.as_chunks_mut::<2>().0 {
            ch.swap(0, 1);
        }
        media::write_png(out, dims.0, dims.1, &bytes, true)
    }
    pub fn export(&self, path: &Path, mut progress: impl FnMut(usize) -> bool) -> Result<()> {
        self.validate()?;
        let total = self.total();
        ensure!(total > 0, "Add a clip before exporting");
        ensure!(!path.exists(), "Output already exists");
        let temp = tempfile::Builder::new().suffix(".mp4").tempfile_in(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?;
        let e = self.output.edit();
        let dims = e.dimensions(false);
        let mut enc = media::encoder(&e, false, false, &self.fps.to_string(), self.fps, |cmd| {
            self.audio_graph(cmd, None)
        })?;
        let mut process = Process(enc.arg(temp.path()).stdin(Stdio::piped()).spawn()?);
        let mut pipe = process.0.stdin.take().unwrap();
        let mut mixer = Mixer {
            deep: true,
            ..Default::default()
        };
        std::thread::scope(|scope| -> Result<()> {
            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
            let writer = scope.spawn(move || -> Result<()> {
                for data in rx {
                    pipe.write_all(&data).context("Sequence encoder stopped")?;
                }
                Ok(())
            });
            for f in 0..total {
                ensure!(progress(f), "Export canceled");
                let data = mixer.frame(self, f, dims)?;
                if tx.send(data).is_err() {
                    break;
                }
            }
            drop(tx);
            writer
                .join()
                .map_err(|_| anyhow::anyhow!("Encoder thread failed"))?
        })?;
        ensure!(process.0.wait()?.success(), "FFmpeg sequence export failed");
        ensure!(progress(total), "Export canceled");
        if e.format == 3 {
            media::tag_panorama(temp.as_file())?;
        }
        temp.persist_noclobber(path)?;
        Ok(())
    }
}
