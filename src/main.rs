#![forbid(unsafe_code)]
use rosmo::{audio, color, edit, extensions, flow, gpu, guided, media, track, video};
mod agent;
mod state;
mod ui;

use anyhow::{Result, ensure};
use rune::AppSpec;
use state::State;
use std::path::Path;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|s| s == "--version" || s == "-V") {
        println!("rosmo {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.get(1).is_some_and(|s| s == "--help" || s == "-h") {
        println!(
            "rosmo [CLIP.OSV | DIRECTORY]\nrosmo agent schema  # headless commands, JSON edits and examples\nrosmo inspect INPUT.OSV\nrosmo render INPUT.OSV OUTPUT.mp4 [EDIT.json]\nrosmo bench INPUT.OSV"
        );
        return Ok(());
    }
    if args.get(1).is_some_and(|s| s == "agent") {
        let input: Result<Vec<_>> = args[2..]
            .iter()
            .map(|v| {
                v.clone()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Expected UTF-8 arguments"))
            })
            .collect();
        match input.and_then(|a| agent::run(&a)) {
            Ok(value) => println!("{value}"),
            Err(err) => {
                println!("{}", serde_json::json!({"error":format!("{err:#}")}));
                std::process::exit(1)
            }
        }
        return Ok(());
    }
    if args.get(1).is_some_and(|s| s == "install") {
        ensure!(args.len() == 3, "rosmo install MODEL.rosmoext");
        let m = extensions::Model::install(Path::new(&args[2]))?;
        eprintln!("Installed {} locally", m.name);
        return Ok(());
    }
    if args.get(1).is_some_and(|s| s == "track-pack") {
        ensure!(
            (4..=5).contains(&args.len()),
            "rosmo track-pack INPUT.OSV EDIT.json [SOURCE_FRAME]"
        );
        let c = media::Clip::load(Path::new(&args[2]))?;
        let e: edit::Edit = serde_json::from_slice(&std::fs::read(&args[3])?)?;
        e.validate(c.frames)?;
        let mut t = if let Some(frame) = args.get(4) {
            e.subject_at(frame.to_string_lossy().parse()?).cloned()
        } else {
            ensure!(e.more_tracks.is_empty(), "Choose a subject by source frame");
            e.tracking
        }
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
        let tool = track::Tool::at(&e, e.start..e.end, start);
        let t = tool.run(
            &c,
            &e,
            e.start..e.end,
            start,
            track::Selection {
                bounds: selection,
                search: None,
                model: std::env::var_os("ROSMO_MODEL")
                    .map(|p| extensions::Model::load(Path::new(&p)))
                    .transpose()?,
            },
            |_| true,
        )?;
        eprintln!(
            "Subject track {}..{} (trim {}..{})",
            t.start, t.end, e.start, e.end
        );
        tool.install(&mut e, t)?;
        e.validate(c.frames)?;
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
            let lut = e.lut.as_deref().map(color::Lut::read).transpose()?;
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
    rune::App::new(AppSpec {
        min_size: Some((1050., 705.)),
        poll: Some(State::poll),
        on_key: Some(State::key),
        ..AppSpec::new("rosmo", (1440., 900.), State::init, ui::view)
    })
    .menu_item(
        rune::MenuItem::new("Rosmo Guide", |s: &mut State, _| ui::guide::open(s, 0))
            .id("rosmo-guide")
            .menu("Help")
            .key_equivalent("mod+/".parse().expect("valid guide shortcut")),
    )
    .menu_item(
        rune::MenuItem::new("Keyboard Shortcuts", |s: &mut State, _| {
            ui::guide::open(s, 1)
        })
        .id("rosmo-shortcuts")
        .menu("Help"),
    )
    .run();
    Ok(())
}

fn bench(path: &Path) -> Result<()> {
    use std::time::Instant;
    let c = media::Clip::load(path)?;
    let mut e = edit::Edit::new(c.frames);
    e.format = 3;
    let dims = e.dimensions(false);
    let lut = if Path::new(color::DJI_LUT).exists() {
        Some(color::Lut::read(Path::new(color::DJI_LUT))?)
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
        let r = video::Render {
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
