//! Compact checks over the same frame map and compositor used by playback.
use crate::{composite::Mixer, media, sequence::Timeline};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

/// A contiguous estimate in the active trim. Range and frame use the
/// visible clock. Source and seed always address the unretimed recording.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct Gap {
    pub index: Option<usize>,
    pub subject: usize,
    pub source: [usize; 2],
    pub range: [usize; 2],
    pub frame: usize,
    pub seed: usize,
}
impl Gap {
    pub fn frames(&self) -> usize {
        self.range[1] - self.range[0]
    }
}

fn intervals(
    e: &crate::edit::Edit,
    start: usize,
    end: usize,
) -> impl Iterator<Item = (usize, [usize; 2])> + '_ {
    e.subjects()
        .enumerate()
        .flat_map(move |(i, t)| t.gaps(start, end).into_iter().map(move |range| (i, range)))
}

pub fn clip_gaps(e: &crate::edit::Edit) -> Vec<Gap> {
    intervals(e, e.start, e.end)
        .map(|(subject, source)| {
            let frame = source[0] + (source[1] - source[0]) / 2;
            Gap {
                index: None,
                subject,
                source,
                range: source,
                frame,
                seed: frame,
            }
        })
        .collect()
}

impl Timeline {
    pub fn tracking_gaps(&self) -> Vec<Gap> {
        let mut gaps = Vec::new();
        for (i, (part, span)) in self.clips.iter().zip(self.spans()).enumerate() {
            for (subject, source) in intervals(&part.edit, part.start, part.end) {
                // Skipped samples cannot cause visible gaps. Keep repeats
                // when calculating severity in output time.
                let Some(r) = part.output_range(source[0]..source[1], self.fps) else {
                    continue;
                };
                let mid = r.start + r.len() / 2;
                gaps.push(Gap {
                    index: Some(i),
                    subject,
                    source,
                    range: [span.start + r.start, span.start + r.end],
                    frame: span.start + mid,
                    seed: part.source_frame(mid, self.fps),
                });
            }
        }
        gaps.sort_by_key(|g| g.range[0]);
        gaps
    }
}

fn choose(t: &Timeline, selection: &str, offset: usize) -> Result<Vec<usize>> {
    let total = t.total();
    ensure!(total > 0, "Empty timeline");
    let mut frames = vec![];
    if let Some(list) = selection.strip_prefix("at=") {
        for f in list.split(',') {
            let f = f
                .parse::<usize>()?
                .checked_sub(offset)
                .context("Before trim")?;
            ensure!(f < total, "Frame outside trim");
            frames.push(f);
        }
    } else if selection == "gaps" {
        let mut gaps = t.tracking_gaps();
        ensure!(
            !gaps.is_empty(),
            "No estimated tracking intervals in this edit"
        );
        gaps.sort_by_key(|g| std::cmp::Reverse(g.frames()));
        frames.extend(gaps.iter().take(36).map(|g| g.frame));
    } else if selection == "captions" {
        ensure!(t.captions_visible(), "Captions hidden or 360° output");
        let n = t.captions.partition_point(|c| c.start < total);
        ensure!(n > 0, "No captions on this timeline");
        for i in 0..n.min(36) {
            let c = &t.captions[if n <= 36 { i } else { i * (n - 1) / 35 }];
            frames.push((c.start + c.end.min(total) - 1) / 2);
        }
    } else if selection == "marks" {
        frames.extend(t.markers().into_iter().map(|m| m.output));
        ensure!(!frames.is_empty(), "No visible markers within this trim");
    } else if selection == "cuts" {
        frames.push(0);
        for (i, p) in t.spans().iter().enumerate().skip(1) {
            let overlap = t.clips[i - 1].join.frames;
            frames.extend([p.start - 1, p.start + overlap / 2, p.start + overlap]);
        }
        frames.push(total - 1);
    } else {
        let n = selection.parse::<usize>()?;
        ensure!((1..=36).contains(&n), "Choose 1–36 samples");
        let n = n.min(total);
        if n == 1 {
            frames.push(total / 2)
        } else {
            frames.extend((0..n).map(|i| i * (total - 1) / (n - 1)));
        }
    }
    frames.sort_unstable();
    frames.dedup();
    ensure!(
        (1..=36).contains(&frames.len()),
        "Use at= to select up to 36 distinct frames"
    );
    Ok(frames)
}

fn stats(pixels: &[u8]) -> [f64; 3] {
    let (mut sum, mut low, mut high) = (0u64, 0, 0);
    for px in pixels.as_chunks::<4>().0 {
        let l = (54 * u64::from(px[0]) + 183 * u64::from(px[1]) + 19 * u64::from(px[2]) + 128) >> 8;
        sum += l;
        low += u64::from(l <= 3);
        high += u64::from(l >= 252);
    }
    let n = (pixels.len() / 4) as f64;
    let mean = |v: u64, scale: f64| (v as f64 * scale * 100. / n).round() / 100.;
    [mean(sum, 1.), mean(low, 100.), mean(high, 100.)]
}

/// Offset maps a stand-alone clip's source coordinates into a one-shot timeline.
pub fn sheet(t: &Timeline, path: &Path, selection: &str, offset: usize) -> Result<Value> {
    t.validate()?;
    ensure!(!path.try_exists()?, "Choose a new output PNG");
    let frames = choose(t, selection, offset)?;
    let (w, h) = match t.output.format {
        0 => (384, 216),
        1 => (180, 320),
        2 => (256, 256),
        _ => (448, 224),
    };
    let cols = frames.len().min(if t.output.format == 1 { 6 } else { 4 });
    let width = cols * w;
    let height = frames.len().div_ceil(cols) * h;
    let mut sheet = vec![0u8; width * height * 4];
    let mut samples = Vec::new();
    let mut mixer = Mixer::default();
    let spans = t.spans();
    for (i, f) in frames.into_iter().enumerate() {
        let pixels = mixer.frame(t, f, (w, h))?;
        for (y, row) in pixels.chunks_exact(w * 4).enumerate() {
            let start = ((i / cols * h + y) * width + i % cols * w) * 4;
            sheet[start..start + w * 4].copy_from_slice(row);
        }
        let mut shots = vec![];
        for (index, (c, s)) in t.clips.iter().zip(&spans).enumerate() {
            if !(s.start..s.end).contains(&f) {
                continue;
            }
            let source = c.source_frame(f - s.start, t.fps);
            let mut e = (*c.edit).clone();
            t.output.apply(&mut e);
            e.transition = t.camera_transition(index, f - s.start);
            let actual = mixer
                .shown_camera(index, source)
                .context("Missing review camera")?;
            let camera = actual.map(|v| (v * 100.).round() as f64 / 100.);
            let track = e.subject_at(source).map(|x| {
                if x.estimated(source) {
                    "estimated"
                } else if x.overlay_at(&e, source, actual).is_none() {
                    "outside"
                } else {
                    "visible"
                }
            });
            shots.push(json!([index, source, camera, track]));
        }
        samples.push(json!([f + offset, shots, stats(&pixels)]));
    }
    media::write_png(path, width, height, &sheet, false)?;
    Ok(
        json!({"revision":t.revision,"output":path,"columns":cols,"tile":[w,h],
        "layout":["frame","shots: [index,source,pan_tilt_roll_fov,tracking]","luma: [mean_8bit,percent_at_most_3,percent_at_least_252]"],"samples":samples}),
    )
}

pub fn verify(t: &Timeline, path: &Path, audio: bool, decode: bool) -> Result<Value> {
    ensure!(path.is_file(), "Missing render");
    let result=media::tool("ffprobe").args(["-v","error","-show_entries","stream=codec_type,codec_name,pix_fmt,width,height,color_space,duration,nb_frames,avg_frame_rate,sample_rate","-of","json","-i"]).arg(path).output()?;
    ensure!(result.status.success(), "Could not probe render");
    let info: Value = serde_json::from_slice(&result.stdout)?;
    let streams = info["streams"].as_array().context("Missing streams")?;
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .context("Missing video")?;
    let sound = streams.iter().find(|s| s["codec_type"] == "audio");
    let (w, h) = t.output.edit().dimensions(false);
    let duration = t.total() as f64 / t.fps;
    let secs = |s: &Value| {
        s["duration"]
            .as_str()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(-1.)
    };
    let mut issues = vec![];
    if video["width"] != w || video["height"] != h {
        issues.push("dimensions");
    }
    if video["codec_name"] != if t.output.hevc { "hevc" } else { "h264" } {
        issues.push("codec");
    }
    if video["pix_fmt"]
        != if t.output.hevc {
            "yuv420p10le"
        } else {
            "yuv420p"
        }
    {
        issues.push("pixel_format");
    }
    if video["color_space"] != "bt709" {
        issues.push("color_space");
    }
    if video["nb_frames"]
        .as_str()
        .and_then(|n| n.parse::<usize>().ok())
        != Some(t.total())
    {
        issues.push("frame_count");
    }
    if (secs(video) - duration).abs() > 0.51 / t.fps {
        issues.push("duration");
    }
    let fps = video["avg_frame_rate"]
        .as_str()
        .and_then(|r| r.split_once('/'))
        .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?));
    if !fps.is_some_and(|r| (r - t.fps).abs() < 0.001) {
        issues.push("frame_rate");
    }
    if sound.is_some() != audio {
        issues.push("audio_presence");
    }
    if let Some(s) = sound {
        if s["codec_name"] != "aac" {
            issues.push("audio_codec");
        }
        if (secs(s) - duration).abs() > 0.05 {
            issues.push("audio_duration");
        }
    }
    let mut levels = vec![];
    if decode {
        let mut cmd = media::tool("ffmpeg");
        cmd.args(["-nostdin", "-nostats", "-hide_banner", "-xerror", "-i"])
            .arg(path)
            .args(["-map", "0:v:0"]);
        if sound.is_some() {
            cmd.args(["-map", "0:a:0", "-af", "volumedetect"]);
        }
        let result = cmd.args(["-f", "null", "-"]).output()?;
        if !result.status.success() {
            issues.push("decode_failed");
        }
        for line in String::from_utf8_lossy(&result.stderr).lines() {
            if let Some((_, v)) = line.rsplit_once("] ")
                && (v.starts_with("mean_volume:") || v.starts_with("max_volume:"))
            {
                levels.push(v.to_owned());
            }
        }
    }
    Ok(
        json!({"revision":t.revision,"ok":issues.is_empty(),"issues":issues,"frames":t.total(),"video":video,"audio":sound,"decode_requested":decode,"levels":levels}),
    )
}
