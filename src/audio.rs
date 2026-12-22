//! Timeline positions and offsets in seconds. The same FFmpeg graph drives
//! monitor playback and exported AAC, including seeks inside a fade.
pub(crate) mod ramp;
use crate::{
    edit::Edit,
    media::{self, Clip, Process},
};
use anyhow::{Result, ensure};
use std::{
    path::Path,
    process::{Command, Stdio},
};

pub fn duration(path: &Path) -> Result<f32> {
    let out = media::tool("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=index:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    ensure!(v["streams"][0].is_object(), "No audio stream");
    let seconds = v["format"]["duration"]
        .as_str()
        .unwrap_or("0")
        .parse::<f32>()?;
    ensure!(
        seconds.is_finite() && seconds > 0.,
        "Unknown track duration"
    );
    Ok(seconds)
}
/// Put a hard limit on generated silence as well as the mixed signal.
/// Using a sample count also avoids timestamp gaps at the end of a fade.
pub(crate) fn finish_mix(sources: &str, n: usize, len: f64) -> String {
    let samples = (len * 48000.).round() as u64;
    format!(
        "{sources}amix=inputs={n}:duration=longest:normalize=0,alimiter=limit=0.97:latency=1,apad=whole_len={samples},atrim=end_sample={samples}[mix]"
    )
}
pub fn mix(cmd: &mut Command, c: &Clip, e: &Edit, f: usize, preview: bool) -> Result<bool> {
    let mut index = if preview { 0 } else { 1 };
    let sound = &e.sound;
    let from = c.seconds(f);
    let len = c.seconds(e.end - f);
    let mut chains = vec![];
    let mut sources = String::new();
    if e.audio && c.has_audio && sound.original > 0. {
        cmd.args(["-ss", &from.to_string(), "-t", &len.to_string(), "-i"])
            .arg(if preview { c.preview_path() } else { &c.path });
        chains.push(format!(
            "[{index}:a:0]aresample=48000,asetpts=PTS-STARTPTS,volume={}[cam]",
            sound.original / 100.
        ));
        sources.push_str("[cam]");
        index += 1;
    }
    if let Some(path) = &sound.track
        && sound.volume > 0.
    {
        let start = f64::from(sound.start);
        let skip = (from - start).max(0.);
        let delay = (start - from).max(0.);
        let dur = f64::from(sound.duration);
        let take = (dur - skip).min(len - delay);
        if take > 0. {
            ensure!(path.is_file(), "Missing soundtrack: {}", path.display());
            cmd.args([
                "-ss",
                &(f64::from(sound.offset) + skip).to_string(),
                "-t",
                &take.to_string(),
                "-i",
            ])
            .arg(path);
            let mut chain = format!(
                "[{index}:a:0]aresample=48000,asetpts=PTS-STARTPTS+{skip}/TB,volume={}",
                sound.volume / 100.
            );
            if sound.fade_in > 0. {
                chain += &format!(",afade=t=in:d={}", sound.fade_in)
            }
            if sound.fade_out > 0. {
                chain += &format!(
                    ",afade=t=out:st={}:d={}",
                    (dur - sound.fade_out as f64).max(0.),
                    sound.fade_out
                )
            }
            chain += &format!(
                ",asetpts=PTS-STARTPTS,adelay={}S:all=1[music]",
                (delay * 48000.).round() as u64
            );
            chains.push(chain);
            sources.push_str("[music]");
        }
    }
    if !preview {
        cmd.args(["-map", "0:v:0"]);
    }
    if chains.is_empty() {
        return Ok(false);
    }
    chains.push(finish_mix(&sources, chains.len(), len));
    cmd.args([
        "-filter_complex",
        &chains.join(";"),
        "-map",
        "[mix]",
        "-ac",
        "2",
        "-ar",
        "48000",
    ]);
    Ok(true)
}
pub fn monitor(c: &Clip, e: &Edit, f: usize) -> Result<Vec<Process>> {
    let mut cmd = media::tool("ffmpeg");
    cmd.args(["-v", "error", "-nostdin"]);
    if !mix(&mut cmd, c, e, f, true)? {
        return Ok(vec![]);
    }
    play(cmd)
}
pub(crate) fn play(mut cmd: Command) -> Result<Vec<Process>> {
    let mut audio = Process(
        cmd.args(["-f", "s16le", "pipe:1"])
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let play = media::tool("ffplay")
        .args([
            "-loglevel",
            "error",
            "-nodisp",
            "-autoexit",
            "-f",
            "s16le",
            "-ar",
            "48000",
            "-ch_layout",
            "stereo",
            "-i",
            "pipe:0",
        ])
        .stdin(audio.0.stdout.take().unwrap())
        .spawn()?;
    Ok(vec![Process(play), audio])
}

#[test]
#[ignore = "Set ROSMO_TEST_CLIP to an OSV longer than two seconds"]
fn timeline_mix_and_seek() -> Result<()> {
    let clip = Clip::load(Path::new(&std::env::var_os("ROSMO_TEST_CLIP").unwrap()))?;
    let dir = tempfile::tempdir()?;
    let track = dir.path().join("tone.wav");
    assert!(
        media::tool("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=f=600:d=2"])
            .arg(&track)
            .status()?
            .success()
    );
    assert!((duration(&track)? - 2.).abs() < 0.01);
    let mut e = Edit::new((clip.fps * 2.) as usize);
    e.audio = false;
    e.sound = crate::edit::Sound {
        track: Some(track),
        start: 0.25,
        offset: 0.1,
        duration: 1.,
        fade_in: 0.3,
        fade_out: 0.3,
        ..Default::default()
    };
    let decode = |f: usize| -> Result<Vec<f32>> {
        let mut cmd = media::tool("ffmpeg");
        cmd.args(["-v", "error"]);
        assert!(mix(&mut cmd, &clip, &e, f, true)?);
        let data = cmd.args(["-f", "f32le", "pipe:1"]).output()?;
        ensure!(
            data.status.success(),
            "{}",
            String::from_utf8_lossy(&data.stderr)
        );
        Ok(data
            .stdout
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| f32::from_le_bytes(*p))
            .collect())
    };
    let a = decode(0)?;
    let level = |data: &[f32], ms: usize| {
        data[ms * 96..(ms + 30) * 96]
            .iter()
            .map(|v| v.abs())
            .sum::<f32>()
            / 2880.
    };
    let peak = level(&a, 750);
    assert!(peak > 0.02 && level(&a, 100) == 0. && level(&a, 1400) == 0.);
    for t in [300, 1160] {
        assert!((0.1..0.4).contains(&(level(&a, t) / peak)));
    }
    let f = (clip.fps * 0.4).round() as usize;
    let b = decode(f)?;
    assert!((level(&b, 0) - level(&a, (clip.seconds(f) * 1000.).round() as usize)).abs() < 0.001);
    Ok(())
}
