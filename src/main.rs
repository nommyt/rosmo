#![forbid(unsafe_code)]
mod audio;
mod djmd;
mod edit;
mod extensions;
mod flow;
mod gpu;
mod guided;
mod media;
mod state;
mod track;
mod ui;

use anyhow::{Result, ensure};
use rune::AppSpec;
use state::State;
use std::{fs::File, path::Path};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|s| s == "install") {
        ensure!(args.len() == 3, "rosmo install MODEL.rosmoext");
        let m = extensions::Model::install(Path::new(&args[2]))?;
        eprintln!("Installed {} locally", m.name);
        return Ok(());
    }
    if args.get(1).is_some_and(|s| s == "track-pack") {
        ensure!(args.len() == 4, "rosmo track-pack INPUT.OSV EDIT.json");
        let c = media::Clip::load(Path::new(&args[2]))?;
        let e: edit::Edit = serde_json::from_slice(&std::fs::read(&args[3])?)?;
        e.validate(c.frames)?;
        let mut t = e
            .tracking
            .ok_or_else(|| anyhow::anyhow!("No subject track"))?;
        if e.level != 2 {
            t.rebase(&c.rig, e.level, 2)
        }
        let file = track::File {
            version: 1,
            source: c
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            frames: c.frames,
            track: t,
        };
        println!("{}", serde_json::to_string(&file)?);
        return Ok(());
    }
    if args.get(1).is_some_and(|s| s == "guide") {
        ensure!(
            args.len() == 5,
            "rosmo guide INPUT.OSV guides.json MODEL.rosmoext"
        );
        let c = media::Clip::load(Path::new(&args[2]))?;
        let g = serde_json::from_slice(&std::fs::read(&args[3])?)?;
        let m = extensions::Model::load(Path::new(&args[4]))?;
        let t = guided::solve(&c, g, &m)?;
        let mut e = edit::Edit::new(c.frames);
        e.start = t.start;
        e.end = t.end;
        e.level = 2;
        e.tracking = Some(t);
        e.validate(c.frames)?;
        println!("{}", serde_json::to_string(&e)?);
        return Ok(());
    }
    if args.len() == 3 && args[1] == "bench" {
        return bench(Path::new(&args[2]));
    }
    if args.get(1).is_some_and(|s| s == "track") {
        ensure!(
            matches!(args.len(), 7 | 9),
            "rosmo track INPUT.OSV EDIT.json SEED_FRAME X Y [X2 Y2]"
        );
        let c = media::Clip::load(Path::new(&args[2]))?;
        let mut e: edit::Edit = serde_json::from_slice(&std::fs::read(&args[3])?)?;
        e.validate(c.frames)?;
        let start = args[4].to_string_lossy().parse::<usize>()?;
        let point = glam::Vec2::new(
            args[5].to_string_lossy().parse()?,
            args[6].to_string_lossy().parse()?,
        );
        let selection = if args.len() == 9 {
            let end = glam::Vec2::new(
                args[7].to_string_lossy().parse()?,
                args[8].to_string_lossy().parse()?,
            );
            track::rect(point, end)
        } else {
            track::rect(
                point - glam::Vec2::new(0.065, 0.11),
                point + glam::Vec2::new(0.065, 0.11),
            )
        };
        let t = track::follow(
            &c,
            &e,
            start,
            selection,
            std::env::var_os("ROSMO_MODEL")
                .map(|p| extensions::Model::load(Path::new(&p)))
                .transpose()?,
            |_| true,
        )?;
        eprintln!(
            "Subject track {}..{} (trim {}..{})",
            t.start, t.end, e.start, e.end
        );
        e.tracking = Some(t);
        println!("{}", serde_json::to_string_pretty(&e)?);
        return Ok(());
    }
    if args
        .get(1)
        .is_some_and(|s| s == "preview" || s == "render" || s == "inspect")
    {
        ensure!(
            args.len() >= 3,
            "rosmo inspect INPUT.OSV | rosmo render INPUT.OSV OUTPUT.mp4 [EDIT.json | START_SECONDS END_SECONDS]"
        );
        let clip = media::Clip::load(Path::new(&args[2]))?;
        let (mut edit, lut) = if args[1] != "inspect" && args.len() == 5 {
            let e: edit::Edit = serde_json::from_slice(&std::fs::read(&args[4])?)?;
            e.validate(clip.frames)?;
            let lut = e.lut.as_deref().map(edit::Lut::read).transpose()?;
            (e, lut)
        } else {
            state::saved(&clip.path.canonicalize()?, clip.frames)?
        };
        if args[1] == "inspect" {
            eprintln!(
                "2 × {} px at {:.3} fps, {} frames, proxy: {}",
                clip.side,
                clip.fps,
                clip.frames,
                clip.proxy.is_some()
            );
            println!("{}", serde_json::to_string_pretty(&edit)?);
            return Ok(());
        }
        ensure!(
            (4..=6).contains(&args.len()),
            "rosmo render INPUT.OSV OUTPUT.mp4 [EDIT.json | START_SECONDS END_SECONDS]"
        );
        if args.len() == 6 {
            edit.start = (args[4].to_string_lossy().parse::<f64>()? * clip.fps).round() as usize;
            edit.end = (args[5].to_string_lossy().parse::<f64>()? * clip.fps).round() as usize;
        }
        return media::encode(
            &clip,
            &edit,
            lut.as_deref(),
            Path::new(&args[3]),
            args[1] == "preview",
            |n| {
                if n % 30 == 0 {
                    eprintln!("Frame {n} / {}", edit.end - edit.start)
                }
                true
            },
        );
    }
    rune::run(AppSpec {
        min_size: Some((1050., 705.)),
        poll: Some(State::poll),
        on_key: Some(State::key),
        ..AppSpec::new("rosmo", (1440., 900.), State::init, ui::view)
    });
    Ok(())
}

fn snapshot(
    c: &media::Clip,
    e: &edit::Edit,
    lut: Option<&edit::Lut>,
    frame: usize,
    path: &Path,
) -> Result<()> {
    let mut d = media::Decoder::new(c, frame, true)?;
    d.advance(frame)?;
    let (w, h) = e.dimensions(false);
    let mut data = d.frame.render(&c.rig, frame, e, lut, (w, h));
    for ch in data.as_chunks_mut::<2>().0 {
        ch.swap(0, 1)
    }
    let mut encoder = png::Encoder::new(File::create_new(path)?, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Sixteen);
    encoder.write_header()?.write_image_data(&data)?;
    Ok(())
}

fn bench(path: &Path) -> Result<()> {
    use std::time::Instant;
    let c = media::Clip::load(path)?;
    let mut e = edit::Edit::new(c.frames);
    e.format = 3;
    let dims = e.dimensions(false);
    let lut = if Path::new(edit::DJI_LUT).exists() {
        Some(edit::Lut::read(Path::new(edit::DJI_LUT))?)
    } else {
        None
    };
    println!("frame,raw_mae,flow_mae,flow_ms,cpu_ms,gpu_ms,mean_delta_8bit");
    for i in 0..10 {
        let f = (i * c.frames) / 10;
        let mut d = media::Decoder::new(&c, f, true)?;
        d.advance(f)?;
        let t = Instant::now();
        let flow = flow::Flow::new(&d.frame, &c.rig, true);
        let fms = t.elapsed().as_secs_f64() * 1e3;
        let (before, after) = flow::metrics(&d.frame, &c.rig, &flow);
        let r = edit::Render {
            frame: &d.frame,
            rig: &c.rig,
            f,
            e: &e,
            lut: lut.as_deref(),
            dims,
            flow: &flow,
        };
        let t = Instant::now();
        let cpu = r.cpu();
        let cms = t.elapsed().as_secs_f64() * 1e3;
        if i == 0 {
            ensure!(gpu::try_render(&r).is_some(), "GPU unavailable")
        }
        let t = Instant::now();
        let gpu = gpu::try_render(&r).ok_or_else(|| anyhow::anyhow!("GPU unavailable"))?;
        let gms = t.elapsed().as_secs_f64() * 1e3;
        let err = cpu
            .as_chunks::<2>()
            .0
            .iter()
            .zip(gpu.as_chunks::<2>().0)
            .map(|(a, b)| u16::from_le_bytes(*a).abs_diff(u16::from_le_bytes(*b)) as u64)
            .sum::<u64>() as f64
            / (cpu.len() / 2) as f64
            / 257.;
        println!("{f},{before:.3},{after:.3},{fms:.2},{cms:.2},{gms:.2},{err:.5}");
    }
    Ok(())
}
