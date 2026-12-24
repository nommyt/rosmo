//! Pitch-preserving camera audio for speed curves. Stream only the shots
//! audible at this position. The music bed stays on the output clock.
use crate::{
    media::{self, Process},
    sequence::Segment,
};
use anyhow::{Context, Result, ensure};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread::JoinHandle,
};
use wsola::{Config, TimeStretch};

const SR: f64 = 48000.;
const HOP: usize = 480;
type Block = [f32; 2 * HOP];

pub(crate) struct Shot {
    pub part: Segment,
    pub start: usize,
    pub end: usize,
    pub offset: f64,
    pub fade_in: usize,
    pub fade_out: usize,
}
struct Input {
    child: Process,
    done: bool,
}
impl Input {
    fn read(&mut self, stage: &mut TimeStretch) -> Result<()> {
        let mut pcm = [0f32; 4096];
        if !self.done {
            let mut bytes = bytemuck::cast_slice_mut(&mut pcm);
            let reader = self
                .child
                .0
                .stdout
                .as_mut()
                .context("Missing camera audio")?;
            while !bytes.is_empty() {
                let n = reader.read(bytes)?;
                if n == 0 {
                    ensure!(self.child.0.wait()?.success(), "Camera audio decode failed");
                    self.done = true;
                    break;
                }
                bytes = &mut bytes[n..];
            }
        }
        // A short audio stream, or the lookahead beyond the trim, is silence.
        stage.push(&pcm);
        Ok(())
    }
}

struct Stage {
    stretch: TimeStretch,
    next: usize,
}
impl Stage {
    fn new() -> Result<Self> {
        let mut stretch = TimeStretch::with_config(
            48000.try_into()?,
            2.try_into()?,
            Config {
                hop_ms: 10.,
                search_ms: 6.,
            },
        )?;
        ensure!(
            stretch.min_output_buff_size() == HOP * 2,
            "Unexpected audio window"
        );
        // Center the first analysis window at the seek point. A one-hop
        // offset otherwise becomes 40 ms of early audio at quarter speed.
        stretch.push(&[0.; HOP * 2]);
        Ok(Self { stretch, next: 0 })
    }
    fn block(
        &mut self,
        position: impl Fn(f64) -> f64,
        mut feed: impl FnMut(&mut TimeStretch) -> Result<()>,
    ) -> Result<Block> {
        if self.next == 0 {
            self.pull(&position, &mut feed)?;
        }
        self.pull(&position, &mut feed)
    }
    fn pull(
        &mut self,
        position: &impl Fn(f64) -> f64,
        feed: &mut impl FnMut(&mut TimeStretch) -> Result<()>,
    ) -> Result<Block> {
        let begin = self.next as f64 / SR;
        let end = (self.next + HOP) as f64 / SR;
        // Use the exact distance travelled over this hop. Sampling just the
        // initial rate can accumulate timing errors over repeated ramps.
        let ratio = (position(end) - position(begin)) / (end - begin);
        self.stretch.set_tempo(ratio as f32);
        let mut out = [0.; HOP * 2];
        loop {
            match self.stretch.pull(&mut out) {
                Ok(n) => {
                    ensure!(n == out.len(), "Short time-stretch block");
                    break;
                }
                Err(wsola::Error::NotEnoughInput) => feed(&mut self.stretch)?,
                Err(err) => return Err(err.into()),
            }
        }
        self.next += HOP;
        Ok(out)
    }
}

struct Voice {
    shot: Shot,
    input: Input,
    offset: f64,
    before: Option<Stage>,
    output: Stage,
    block: Block,
    cursor: usize,
}
impl Voice {
    fn open(shot: Shot, from: usize) -> Result<Self> {
        let c = &shot.part;
        let skip = from.saturating_sub(shot.start) as f64 / SR;
        let offset = c.elapsed(c.start as f64) + (skip + shot.offset) * c.fps;
        let source = c.source_at(offset);
        let child = Process(
            media::tool("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-ss",
                    &(source / c.fps).to_string(),
                    "-t",
                    &((c.end as f64 - source) / c.fps).max(0.001).to_string(),
                    "-i",
                ])
                .arg(&c.source)
                .args([
                    "-map", "0:a:0", "-ar", "48000", "-ac", "2", "-f", "f32le", "pipe:1",
                ])
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let before = if c.curve.iter().any(|&(_, v)| v > 4.) {
            Some(Stage::new()?)
        } else {
            None
        };
        Ok(Self {
            shot,
            input: Input { child, done: false },
            offset,
            before,
            output: Stage::new()?,
            block: [0.; 2 * HOP],
            cursor: HOP,
        })
    }

    fn next(&mut self) -> Result<Block> {
        let c = &self.shot.part;
        let origin = c.source_at(self.offset);
        let source = |t: f64| (c.source_at(self.offset + t * c.fps) - origin) / c.fps;
        let input = &mut self.input;
        let Some(first) = &mut self.before else {
            return self.output.block(source, |stage| input.read(stage));
        };
        // WSOLA supports 0.25–4×. This intermediate clock keeps both
        // stages inside that range even for a single 0.25× to 8× sweep.
        let middle = |t: f64| 0.75 * t + 0.25 * source(t);
        let upstream = |m: f64| {
            let (mut lo, mut hi) = (m / 2.75, m / 0.8125);
            for _ in 0..44 {
                let mid = (lo + hi) * 0.5;
                if middle(mid) < m { lo = mid } else { hi = mid }
            }
            source((lo + hi) * 0.5)
        };
        self.output.block(middle, |stage| {
            let block = first.block(upstream, |s| input.read(s))?;
            stage.push(&block);
            Ok(())
        })
    }
    fn mix(&mut self, start: usize, dst: &mut [f32]) -> Result<()> {
        for (i, pair) in dst.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let now = start + i;
            if !(self.shot.start..self.shot.end).contains(&now) {
                continue;
            }
            if self.cursor == HOP {
                self.block = self.next()?;
                self.cursor = 0;
            }
            let s = &self.shot;
            let mut gain = s.part.volume / 100.;
            if now - s.start < s.fade_in {
                gain *= (now - s.start) as f32 / s.fade_in as f32
            }
            if s.end - now < s.fade_out {
                gain *= (s.end - now) as f32 / s.fade_out as f32
            }
            for (ch, x) in pair.iter_mut().enumerate() {
                *x += self.block[2 * self.cursor + ch] * gain
            }
            self.cursor += 1;
        }
        Ok(())
    }
}

fn stream(mut shots: Vec<Shot>, from: usize, until: usize, mut writer: impl Write) -> Result<()> {
    shots.sort_by_key(|s| s.start);
    let end = shots
        .iter()
        .map(|s| s.end)
        .max()
        .context("Missing speed curve")?
        .min(until);
    let mut shots = shots.into_iter().peekable();
    let mut active = Vec::<Voice>::new();
    for pos in (from..end).step_by(HOP) {
        let size = HOP.min(end - pos);
        active.retain(|v| v.shot.end > pos);
        while shots.peek().is_some_and(|s| s.start < pos + size) {
            active.push(Voice::open(shots.next().unwrap(), pos)?);
        }
        let mut mix = [0.; 2 * HOP];
        for v in &mut active {
            v.mix(pos, &mut mix[..size * 2])?;
        }
        writer.write_all(bytemuck::cast_slice(&mix[..size * 2]))?;
    }
    Ok(())
}

pub(crate) type Worker = JoinHandle<Result<()>>;

/// One additional pipe for all ramps, regardless of the number of cuts.
/// The encoder already consumes video on standard input.
#[cfg(unix)]
pub(crate) fn connect(
    cmd: &mut Command,
    shots: Vec<Shot>,
    from: usize,
    until: usize,
) -> Result<Worker> {
    use command_fds::{CommandFdExt, FdMapping};
    let (read, write) = std::io::pipe()?;
    cmd.fd_mappings(vec![FdMapping {
        parent_fd: read.into(),
        child_fd: 3,
    }])?;
    cmd.args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i", "pipe:3"]);
    Ok(std::thread::Builder::new()
        .name("rosmo-curve-audio".into())
        .spawn(move || stream(shots, from, until, write))?)
}
#[cfg(not(unix))]
pub(crate) fn connect(_: &mut Command, _: Vec<Shot>, _: usize, _: usize) -> Result<Worker> {
    anyhow::bail!("Speed curve audio requires macOS or Linux. Mute camera audio for this shot.")
}
