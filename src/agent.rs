use rosmo::sequence::{Change, Segment, Timeline};
// Machine interface. One JSON response on stdout, diagnostics on stderr.
use anyhow::{Context, Result, bail, ensure};
use rosmo::{
    edit::Edit,
    extensions,
    history::{self, Action},
    library::{self, Folder},
    media,
    project::{self, Project},
    track,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};

fn schema() -> Value {
    json!({
        "handoffs":["smooth","linear","cut","manual"],"subject_sections":"subjects lists [start,end) intervals in source frames. follow.at selects a section by a covered source frame. follow.split cuts it at a source frame. follow.remove deletes only that section. follow.handoff sets the incoming transition between adjacent paths. add-track requires an untracked range.",
        "tracking_bridge":"follow.bridge [left,right] replaces intervening samples with estimates between two observed source frames, preserving the endpoints.",
        "tracking_view":"Append --view PAN TILT FOV after the box or optional model for track, add-track, recover-track, pin-track and retrack to select on a matching scout image.",
        "api":1,"prefix":"rosmo agent","commands":[
            "gaps PROJECT","timeline DIRECTORY gaps","review PROJECT OUTPUT.png [COUNT|marks|gaps|at=FRAME,...]","verify PROJECT RENDER.mp4 [--decode]","query PROJECT JSON_POINTER ...",
            "timeline DIRECTORY track REVISION INDEX OUTPUT_FRAME LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]","timeline DIRECTORY review OUTPUT.png [COUNT|cuts|marks|captions|gaps|at=FRAME,...]","timeline DIRECTORY srt OUTPUT.srt","keyframes PROJECT FIRST LAST","timeline DIRECTORY keyframes INDEX FIRST LAST","timeline DIRECTORY verify RENDER.mp4 [--decode]","timeline DIRECTORY query JSON_POINTER ...",
            "guide [TOPIC]","diff PROJECT [redo]","timeline DIRECTORY diff [redo]","history PROJECT","undo PROJECT REVISION","redo PROJECT REVISION","timeline DIRECTORY history","timeline DIRECTORY undo REVISION","timeline DIRECTORY redo REVISION",
            "new NAME","folder DIRECTORY [VIDEO ...]","recent","cut DIRECTORY VIDEO PROJECT.rosmo","apply-cut DIRECTORY PROJECT.rosmo",
            "init INPUT.OSV PROJECT","inspect PROJECT","summary PROJECT [FRAME]","validate PROJECT","edit PROJECT PATCH.json|-",
            "seams PROJECT [START_FRAME] [COUNT] [--summary]","playback PROJECT [START_FRAME] [COUNT]",
            "board PROJECT REVISION [TARGET_Y]",
            "save-view PROJECT FRAME OUTPUT.rosmoview","load-view PROJECT REVISION PRESET.rosmoview [angle|path]",
            "fix-view PROJECT REVISION FRAME RADIUS_FRAMES PAN TILT ROLL FOV",
            "scout PROJECT SEED PAN TILT FOV OUTPUT.png","timeline DIRECTORY scout INDEX OUTPUT_FRAME PAN TILT FOV OUTPUT.png",
            "add-track PROJECT REVISION SEED START END LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]",
            "timeline DIRECTORY add-track REVISION INDEX OUTPUT_FRAME START END LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]",
            "track PROJECT REVISION SEED LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]",
            "pin-track PROJECT REVISION SEED RADIUS_FRAMES LEFT TOP RIGHT BOTTOM",
            "retrack PROJECT REVISION SEED RADIUS_FRAMES LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]",
            "recover-track PROJECT REVISION SEED LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]",
            "timeline DIRECTORY pin-track REVISION INDEX OUTPUT_FRAME RADIUS_FRAMES LEFT TOP RIGHT BOTTOM",
            "timeline DIRECTORY retrack REVISION INDEX OUTPUT_FRAME RADIUS_FRAMES LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]",
            "timeline DIRECTORY recover-track REVISION INDEX OUTPUT_FRAME LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]",
            "sheet PROJECT OUTPUT.png [COUNT]","still PROJECT FRAME OUTPUT.png","export PROJECT OUTPUT.mp4 [--background JOB_DIRECTORY]",
            "status JOB_DIRECTORY","cancel JOB_DIRECTORY",
            "timeline DIRECTORY [show|inspect]","timeline DIRECTORY camera OUTPUT_FRAME [INDEX]","timeline DIRECTORY edit PATCH.json|-","timeline DIRECTORY still FRAME OUTPUT.png","timeline DIRECTORY export [OUTPUT.mp4] [--background JOB_DIRECTORY]"
        ],
        "timeline":{"example":{"revision":0,"ops":[{"op":"add","source":"one.OSV","start":0,"end":90},{"op":"add","source":"two.OSV"},{"op":"transition","index":0,"kind":"dissolve","frames":12}]},"ops":["add source or project [index,start,end]","trim index [start,end]","split index frame","mark [index] mark","highlights index before after [color]","move index to","duplicate index","grade index [exposure,contrast,saturation,warmth,tint,shadows,highlights,strength]","copy_color index from","remove index","transition index kind frames","speed index speed (0.25 to 8, clears curve)","speed_ramp index preset OR points [[source_boundary,speed],...] (2 to 32)","bake_track index","follow index settings (same as clip follow)","camera_move index kind","camera_effect index [replace=existing_start] [effect={kind,start,end,shape,strength}] (omit effect to remove)","caption [from] cue {start,end,text,style?}","split_caption start frame","remove_caption start","import_srt path [replace,style]","caption_visibility visible","caption_style style {look:box|outline|yellow|title|mono,size:3-12,y:5-95}","stabilize index [level,flow] (level 0 off, 1 horizon, 2 lock, 3 smooth, flow boolean)","bank index strength (0 to 100)","keyframe index frame [camera,radius]","move_keyframe index frame to","remove_keyframe index frame","motion index [easing,blur]","connection index frame curve","volume index volume","music path [start,offset,duration,volume,fade_in,fade_out]","clear_music","detach_audio index","add_audio path [settings]","audio lane settings {start,offset,duration,volume,fade_in,fade_out,muted}","split_audio lane frame","remove_audio lane","output [format,size,quality,hevc,hardware]"],"transitions":rosmo::sequence::Kind::GRID.into_iter().flatten().collect::<Vec<_>>(),"speed_ramps":rosmo::sequence::Ramp::GRID.into_iter().flatten().map(|(_,kind)|kind).collect::<Vec<_>>(),"camera_effects":rosmo::effects::Kind::GRID.into_iter().flatten().map(|(_,kind)|kind).collect::<Vec<_>>(),"effect_shapes":rosmo::effects::Shape::ALL,"connection_curves":rosmo::edit::Curve::PRESETS,"camera_moves":rosmo::sequence::CameraMove::GRID.into_iter().flatten().map(|(_,kind)|kind).collect::<Vec<_>>(),"units":"Zero-based. Trim, split, camera keys and correction radii use source frames. Camera angles use the output lens. Transition after index uses output frames. Music times in seconds, volume in percent."},
        "patch_example":{"revision":0,"preset":"reels","set":{"start":0,"end":60,"color":{"profile":1,"mix":65},"hardware":true},"keyframe":{"frame":0,"camera":[0,0,0,48]}},
        "marker":{"frame":"required, source with index or in a clip, output without index","label":"optional, 80 characters","color":["amber","mint","blue","rose","violet"],"to":"move to frame","remove":"delete when true"},
        "patch":{"key_range":"delete, move, reverse, duplicate or paste a key block. See guide edit-keyframe-ranges","marks":"array of marker changes","revision":"required","preset":["tiktok","reels","landscape","panorama","pov","smooth-pov"],"look":"optional .rosmolook path","track_file":"optional .rosmotrack path","follow":"at (source frame), split (source frame), remove (boolean), optional start, end, smooth (0-100), offset [pan, tilt], mode (both, pan, tilt), ease_seconds (0-5), bridge [left,right] between observed source frames on active track","camera_move":"one of timeline.camera_moves over the current trim","set":"partial edit object, effects=[{kind,start,end,shape,strength}], arrays replace whole arrays, tracking accepts null to clear","keyframe":"upsert one frame and camera","connection":"{frame,curve} outgoing source key, curve from timeline.connection_curves or {custom:[x1,y1,x2,y2]} with coordinates in 0..1 and x1 <= x2"},
        "edit":Edit::new(120),"units":{"start":"inclusive frame","end":"exclusive frame","camera":["yaw degrees","pitch degrees","roll degrees","horizontal field of view degrees"],"track":"normalized XY corners in the uncropped monitor","audio":"seconds","file_paths":"resolved from current working directory"},
        "fields":{"bank":"0–100% FPV roll in turns, inactive in panorama. Timeline op bank takes index and strength.","action_lens":"boolean, 16:9 action projection scaled by curvature","curvature":"0 rectilinear to 1 stereographic","easing":["smooth","linear","ease-in","ease-out","hold"],"blur":["off","90°","180°","360°"],"format":["16:9","9:16","1:1","360"],"size":["720","1080","2160","1440"],"level":["off","horizon","lock","smooth"],"quality":["draft","balanced","master"],"grade":["exposure EV","contrast","saturation","warmth","tint","shadows","highlights"],"tone":["blacks","whites","gamma","vibrance","hue"],"color.input":["legacy","Rec.709","sRGB"],"color.profile":["neutral","alpine","film","mono"],"color.bands":"Red, yellow, green, cyan, blue, magenta. Each is [hue degrees, saturation, luminance]"},
        "background":"Use a new job directory. Status contains state, completed and total. Terminal states are done, canceled and failed. Jobs use a snapshot of the edit.",
    })
}
fn subjects(e: &Edit) -> Vec<[usize; 2]> {
    e.subjects().map(|t| [t.start, t.end]).collect()
}
fn summary(p: &Project) -> Value {
    json!({"revision":p.revision,"frames":p.frames,"trim":[p.edit.start,p.edit.end],"dimensions":p.edit.dimensions(false),"source":p.source,"marks":p.edit.marks,"subjects":subjects(&p.edit)})
}
fn scout_view(args: &[String]) -> Result<[f32; 3]> {
    ensure!(args.len() == 3, "Expected PAN TILT FOV");
    Ok([args[0].parse()?, args[1].parse()?, args[2].parse()?])
}
fn selection(cmd: &str, mut args: &[String]) -> Result<(track::Tool, track::Selection)> {
    let search = if let Some(i) = args.iter().position(|v| v == "--view") {
        let view = scout_view(&args[i + 1..])?;
        args = &args[..i];
        Some(view)
    } else {
        None
    };
    let tool = match cmd {
        "add-track" => {
            let [a, b, rest @ ..] = args else {
                bail!("Expected source start and end")
            };
            args = rest;
            track::Tool::Add(a.parse()?, b.parse()?)
        }
        "recover-track" => track::Tool::Recover,
        "track" => track::Tool::Replace,
        "pin-track" | "retrack" => {
            let (radius, rest) = args
                .split_first()
                .context("Missing radius in source frames")?;
            args = rest;
            if cmd == "pin-track" {
                track::Tool::Pin(radius.parse()?)
            } else {
                track::Tool::Retrack(radius.parse()?)
            }
        }
        _ => bail!("Unknown tracking command"),
    };
    ensure!(
        args.len() == 4 || args.len() == 5 && cmd != "pin-track",
        "Expected LEFT TOP RIGHT BOTTOM and optional model for automatic tracking"
    );
    let bounds = [
        args[0].parse()?,
        args[1].parse()?,
        args[2].parse()?,
        args[3].parse()?,
    ];
    let model = args
        .get(4)
        .map(|path| extensions::Model::load(Path::new(path)))
        .transpose()?;
    Ok((
        tool,
        track::Selection {
            bounds,
            model,
            search,
        },
    ))
}

fn mutate(
    path: &Path,
    action: Action,
    op: impl FnOnce(&mut Project) -> Result<()>,
) -> Result<Value> {
    let mut p = Project::open(path)?;
    op(&mut p)?;
    p.edit.validate(p.frames)?;
    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock");
    let file = fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock)?;
    file.lock()?;
    let latest = Project::open(path)?;
    ensure!(
        latest.revision == p.revision && latest.source == p.source,
        "Concurrent edit. Inspect and retry"
    );
    history::commit(path, &mut p, None, action)?;
    Ok(summary(&p))
}
fn render(p: &Project, output: &Path, job: Option<&Path>) -> Result<Value> {
    run_export(
        p.revision,
        p.edit.end - p.edit.start,
        output,
        job,
        |progress| {
            rosmo::gpu::prewarm();
            media::export(
                p.clip()?.as_ref(),
                &p.edit,
                p.lut()?.as_deref(),
                output,
                progress,
            )
        },
    )
}
fn run_export(
    revision: u64,
    total: usize,
    output: &Path,
    job: Option<&Path>,
    export: impl FnOnce(&mut dyn FnMut(usize) -> bool) -> Result<()>,
) -> Result<Value> {
    let started = Instant::now();
    let status = |state: &str, n: usize, err: Option<String>| -> Result<Value> {
        let v = json!({"state":state,"revision":revision,"output":output,"completed":n,"total":total,"elapsed":started.elapsed().as_secs_f64(),"error":err});
        if let Some(j) = job {
            project::write(&j.join("status.json"), &v, true)?;
        }
        Ok(v)
    };
    let mut n = 0;
    let run = || -> Result<()> {
        status("running", 0, None)?;

        let mut last = Instant::now();
        export(&mut |i| {
            n = i;
            if let Some(dir) = job {
                if dir.join("cancel").exists() {
                    return false;
                }
                if last.elapsed().as_millis() >= 250 {
                    if status("running", n, None).is_err() {
                        return false;
                    }
                    last = Instant::now()
                }
            }
            true
        })
    };
    match run() {
        Ok(()) => status("done", total, None),
        Err(e) => {
            status(
                if job.is_some_and(|j| j.join("cancel").exists()) {
                    "canceled"
                } else {
                    "failed"
                },
                n,
                Some(format!("{e:#}")),
            )?;
            Err(e)
        }
    }
}
fn spawn(path: &Path, out: &Path, job: &Path) -> Result<Value> {
    let p = Project::open(path)?;
    queue(
        &p,
        p.revision,
        p.edit.end - p.edit.start,
        out,
        job,
        "_worker",
    )
}
fn queue(
    p: &impl serde::Serialize,
    revision: u64,
    total: usize,
    out: &Path,
    job: &Path,
    worker: &str,
) -> Result<Value> {
    let out = std::path::absolute(out)?;
    ensure!(
        !out.exists() && out.parent().is_some_and(Path::is_dir),
        "Choose a new output path in an existing directory"
    );
    fs::create_dir(job).context("Choose a new job directory")?;
    let dir = job.canonicalize()?;
    project::write(&dir.join("project.json"), &p, false)?;
    let state = json!({"state":"queued","job":dir,"output":out,"revision":revision,"completed":0,"total":total});
    project::write(&dir.join("status.json"), &state, false)?;
    let mut cmd = Command::new(std::env::current_exe()?);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let child = cmd
        .args(["agent", worker])
        .arg(&dir)
        .arg(&out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create_new(dir.join("log.txt"))?)
        .spawn();
    if let Err(error) = child {
        project::write(
            &dir.join("status.json"),
            &json!({"state":"failed","error":error.to_string()}),
            true,
        )?;
        return Err(error.into());
    }
    Ok(state)
}
fn query(doc: impl serde::Serialize, paths: &[String]) -> Result<Value> {
    ensure!((1..=24).contains(&paths.len()), "Choose 1–24 JSON pointers");
    let doc = serde_json::to_value(doc)?;
    let mut values = json!({});
    for p in paths {
        ensure!(p.starts_with('/'), "Use a JSON pointer starting with /");
        let v = doc
            .pointer(p)
            .with_context(|| format!("Missing field {p}"))?;
        values[p] = v.clone();
    }
    ensure!(
        serde_json::to_vec(&values)?.len() <= 16384,
        "Narrow the requested fields or use inspect"
    );
    Ok(json!({"revision":doc["revision"],"values":values}))
}
pub fn run(a: &[String]) -> Result<Value> {
    let p = |i: usize| Path::new(&a[i]);
    match (a.first().map(String::as_str), a.len()) {
        (None, _) | (Some("schema" | "--help"), 1) => Ok(schema()),
        (Some("guide"), 1 | 2) => rosmo::guide::read(a.get(1).map(String::as_str)),
        (Some("diff"), 2 | 3) => {
            ensure!(
                a.len() == 2 || a[2] == "redo",
                "Expected diff PROJECT [redo]"
            );
            history::diff(p(1), Project::open(p(1))?.revision, a.len() == 3)
        }
        (Some("history"), 2) => {
            let doc = Project::open(p(1))?;
            Ok(history::inspect(p(1), doc.revision)?.summary(doc.revision))
        }
        (Some("undo" | "redo"), 3) => mutate(
            p(1),
            if a[0] == "undo" {
                Action::Undo
            } else {
                Action::Redo
            },
            |doc| {
                ensure!(a[2].parse::<u64>()? == doc.revision, "Revision mismatch");
                Ok(())
            },
        ),
        (Some("gaps"), 2) => {
            let doc = Project::open(p(1))?;
            Ok(
                json!({"revision":doc.revision,"clock":"source","gaps":rosmo::review::clip_gaps(&doc.edit)}),
            )
        }
        (Some("keyframes"), 4) => {
            let doc = Project::open(p(1))?;
            let e = &doc.edit;
            let block = e.copy_keys(
                e.start..e.end,
                doc.clip()?.fps,
                a[2].parse()?,
                a[3].parse()?,
            )?;
            Ok(json!({"revision":doc.revision,"block":block}))
        }
        (Some("query"), 3..) => query(Project::open(p(1))?, &a[2..]),
        (Some("review" | "verify"), 3 | 4) => {
            let doc = Project::open(p(1))?;
            let clip = doc.clip()?;
            let start = doc.edit.start;
            let s = &doc.edit.sound;
            let audio = (clip.has_audio && doc.edit.audio && s.original > 0.)
                || (s.track.is_some()
                    && s.volume > 0.
                    && (s.start as f64) < doc.edit.end as f64 / clip.fps
                    && ((s.start + s.duration) as f64) > start as f64 / clip.fps);
            let mut t = Timeline::default();
            t.insert(0, segment(&clip, doc.edit))?;
            t.revision = doc.revision;
            if a[0] == "review" {
                rosmo::review::sheet(&t, p(2), a.get(3).map_or("6", String::as_str), start)
            } else {
                ensure!(a.len() == 3 || a[3] == "--decode", "Expected --decode");
                rosmo::review::verify(&t, p(2), audio, a.len() == 4)
            }
        }
        (Some("timeline"), 2..) => timeline(p(1), &a[2..]),
        (Some("_sequence"), 3) => {
            let t: Timeline = project::read(&p(1).join("project.json"))?;
            t.validate()?;
            run_export(t.revision, t.total(), p(2), Some(p(1)), |progress| {
                t.export(p(2), progress)
            })
        }
        (Some("recent"), 1) => Ok(serde_json::to_value(library::recent())?),
        (Some("new"), 2) | (Some("folder"), 2..) => {
            let folder = if a[0] == "new" {
                Folder::create(&library::documents()?, &a[1])?
            } else {
                Folder::open(p(1), &a[2..].iter().map(PathBuf::from).collect::<Vec<_>>())?
            };
            if a[0] == "new" || a.len() > 2 {
                folder.remember()?;
            }
            let videos:Vec<_>=folder.videos.iter().map(|path|json!({"source":path,"edited":Folder::edit_path(&folder.root,path).is_file(),"output":Folder::output(&folder.root,path,None).ok()})).collect();
            Ok(json!({"directory":folder.root,"clips":videos}))
        }
        (Some("apply-cut"), 3) => {
            let folder = Folder::open(p(1), &[])?;
            let doc = Project::open(p(2))?;
            ensure!(
                folder.videos.contains(&doc.source),
                "Clip is not in this folder project"
            );
            doc.clip()?;
            doc.lut()?;
            let dest = Folder::edit_path(&folder.root, &doc.source);
            let parent = dest.parent().unwrap();
            ensure!(!parent.is_symlink(), "Project edits must be local");
            fs::create_dir_all(parent)?;
            project::write(&dest, &doc.edit, false)
                .context("Could not save a fresh folder cut. Existing edits are protected")?;
            Ok(json!({"directory":folder.root,"clip":summary(&doc)}))
        }
        (Some("cut"), 4) => {
            let folder = Folder::open(p(1), &[])?;
            let source = p(2).canonicalize()?;
            ensure!(
                folder.videos.contains(&source),
                "Clip is not in this folder project"
            );
            let c = media::Clip::load(&source)?;
            let edit = crate::state::read_edit(Some(&folder.root), &source, c.frames)?;
            let doc = Project::from_clip(&c, edit)?;
            project::write(p(3), &doc, false)?;
            Ok(
                json!({"project":p(3),"clip":summary(&doc),"output":Folder::output(&folder.root,&source,None)?}),
            )
        }
        (Some("init"), 3) => {
            let c = media::Clip::load(p(1))?;
            let doc = Project::from_clip(&c, Edit::new(c.frames))?;
            project::write(p(2), &doc, false)?;
            Ok(json!({"project":p(2),"fps":c.fps,"clip":summary(&doc)}))
        }
        (Some("inspect"), 2) => Ok(serde_json::to_value(Project::open(p(1))?)?),
        (Some("summary"), 2 | 3) => {
            let doc = Project::open(p(1))?;
            let mut v = summary(&doc);
            let e = &doc.edit;
            let frame = a
                .get(2)
                .map(|s| s.parse::<usize>())
                .transpose()?
                .unwrap_or(e.start);
            ensure!(frame < doc.frames, "Frame outside source");
            v["frame"] = frame.into();
            v["camera"] = json!(e.at(frame));
            let actual = if e.bank > 0. {
                e.framed(&doc.clip()?.rig, frame)
            } else {
                e.effected(frame, e.at(frame))
            };
            v["bank"] = e.bank.into();
            v["level"] = e.level.into();
            v["flow"] = e.flow.into();
            v["render_camera"] = json!(actual);
            v["effects"] = json!(e.effects);
            v["effect"] = json!(e.effect_at(frame));
            v["render_curvature"] = e.render_curvature(frame).into();
            v["keys"] = e.keys.len().into();
            v["connection"] = json!(e.connection(frame));
            v["connections"] = json!(e.connections);
            v["level"] = e.level.into();
            v["curvature"] = e.curvature.into();
            v["action_lens"] = e.action_lens.into();
            v["color"] = json!(e.color);
            v["tracking"]=e.nearby(frame).map_or(Value::Null,|t|{
                let estimated=(t.start.max(e.start)..t.end.min(e.end)).filter(|&i|t.estimated(i)).count();
                json!({"active":t.contains(frame),"handoff":t.handoff,"start":t.start,"end":t.end,"smooth":t.smooth,"offset":t.offset,"mode":t.mode,"ease_seconds":t.ease_seconds,"gaps":t.gaps(e.start,e.end),"estimated_in_trim":estimated,"box":t.overlay_at(e,frame,actual)})
            });
            Ok(v)
        }
        (Some("playback"), 2..=4) => {
            let doc = Project::open(p(1))?;
            let e = &doc.edit;
            let first = a.get(2).map(|v| v.parse()).transpose()?.unwrap_or(e.start);
            ensure!((e.start..e.end).contains(&first), "Start outside trim");
            let count = a
                .get(3)
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or((e.end - first).min(121));
            ensure!(
                (2..=1800).contains(&count) && count <= e.end - first,
                "Choose 2–1800 frames within the trim"
            );
            let c = doc.clip()?;
            let lut = doc.lut()?;
            let dims = e.monitor(false, false);
            let seek = Instant::now();
            let mut decoder = media::Decoder::monitor(&c, first)?;
            let mut draw = |i| decoder.display(&c, i, e, lut.as_deref(), dims).map(drop);
            draw(first)?;
            let first_ms = seek.elapsed().as_secs_f64() * 1000.;
            let mut times = Vec::with_capacity(count - 1);
            let start = Instant::now();
            for i in first + 1..first + count {
                let t = Instant::now();
                draw(i)?;
                times.push(t.elapsed().as_secs_f64() * 1000.);
            }
            let fps = times.len() as f64 / start.elapsed().as_secs_f64();
            times.sort_unstable_by(f64::total_cmp);
            Ok(
                json!({"revision":doc.revision,"start":first,"count":count,"dimensions":dims,"adapter":rosmo::gpu::label(),
            "parallel_lenses":decoder.parallel_lenses(),"flow":e.flow,"level":e.level,"source_fps":c.fps,
            "first_ms":first_ms,"steady_fps":fps,"median_ms":times[times.len()/2],"p95_ms":times[times.len()*95/100]}),
            )
        }
        (Some("seams"), 2..=5) => {
            let compact = a.last().is_some_and(|s| s == "--summary");
            let a = &a[..a.len() - usize::from(compact)];
            ensure!(
                (2..=4).contains(&a.len()),
                "Expected seams PROJECT [START_FRAME] [COUNT] [--summary]"
            );
            let doc = Project::open(p(1))?;
            let e = &doc.edit;
            let first = a.get(2).map(|v| v.parse()).transpose()?.unwrap_or(e.start);
            ensure!((e.start..e.end).contains(&first), "Start outside trim");
            let count = a
                .get(3)
                .map(|v| v.parse())
                .transpose()?
                .unwrap_or((e.end - first).min(18));
            let max = if compact { 1800 } else { 120 };
            ensure!(
                (1..=max).contains(&count) && count <= e.end - first,
                "Choose 1–{max} frames within the trim"
            );
            let clip = doc.clip()?;
            ensure!(clip.rig.projection == 0., "Select a dual-lens recording");
            let mut d = media::Decoder::new(&clip, first, true)?;
            let mut rows = Vec::with_capacity(count);
            for i in first..first + count {
                d.advance(i)?;
                let field = d.motion.at(&d.frame, &clip.rig, i, e.flow);
                rows.push(rosmo::flow::seam_metrics(&d.frame, &clip.rig, field));
            }
            let mean = |get: fn(&rosmo::flow::SeamMetrics) -> f32| {
                rows.iter().map(get).sum::<f32>() / count as f32
            };
            let worst = rows
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.balanced_mae.total_cmp(&b.1.balanced_mae))
                .unwrap()
                .0;
            let mut report = json!({
                "revision":doc.revision, "start":first, "count":count, "flow":e.flow,
                "units":"absolute luma difference scaled by 255", "worst_frame":first+worst,
                "mean":{"raw_mae":mean(|m|m.raw_mae), "warped_mae":mean(|m|m.warped_mae), "balanced_mae":mean(|m|m.balanced_mae),"p95":mean(|m|m.p95)}
            });
            if !compact {
                report["frames"] = json!(rows);
            }
            Ok(report)
        }
        (Some("validate"), 2) => {
            let doc = Project::open(p(1))?;
            doc.clip()?;
            doc.lut()?;
            if let Some(audio) = &doc.edit.sound.track {
                rosmo::audio::duration(audio)?;
            }
            Ok(summary(&doc))
        }
        (Some("edit"), 3) => {
            let patch: project::Patch = if a[2] == "-" {
                serde_json::from_reader(std::io::stdin().take(8_000_000))?
            } else {
                project::read(p(2))?
            };
            let label = patch.note.clone().unwrap_or_else(|| {
                let mut keys = vec![];
                if patch.look.is_some() {
                    keys.push("look");
                }
                if patch.preset.is_some() {
                    keys.push("preset");
                }
                if patch.track_file.is_some() || patch.follow.is_some() {
                    keys.push("tracking");
                }
                if patch.camera_move.is_some() {
                    keys.push("camera move");
                }
                if patch.key_range.is_some() {
                    keys.push("key range");
                }
                if patch.connection.is_some() {
                    keys.push("camera curve");
                }
                if patch.keyframe.is_some() {
                    keys.push("keyframe");
                }
                if let Some(Value::Object(m)) = &patch.set {
                    keys.extend(m.keys().map(String::as_str));
                }
                format!("Edit {}", keys.join(", "))
            });
            mutate(p(1), Action::Edit(&label), |doc| {
                let c = doc.clip()?;
                doc.apply(&c, patch)
            })
        }
        (Some("save-view"), 4) => {
            let doc = Project::open(p(1))?;
            let frame = a[2].parse()?;
            let preset = rosmo::view::View::capture(doc.clip()?.as_ref(), &doc.edit, frame)?;
            preset.save(p(3))?;
            Ok(json!({"view":p(3),"frame":frame,"revision":doc.revision}))
        }
        (Some("load-view"), 4 | 5) => mutate(p(1), Action::Edit(&a[0]), |doc| {
            ensure!(a[2].parse::<u64>()? == doc.revision, "Revision mismatch");
            let path_mode = match a.get(4).map(String::as_str) {
                None | Some("angle") => false,
                Some("path") => true,
                _ => bail!("Choose angle or path"),
            };
            doc.edit = rosmo::view::View::load(p(3), doc.clip()?.as_ref(), &doc.edit, path_mode)?;
            Ok(())
        }),
        (Some("fix-view"), 9) => mutate(p(1), Action::Edit(&a[0]), |doc| {
            ensure!(a[2].parse::<u64>()? == doc.revision, "Revision mismatch");
            doc.edit = rosmo::view::correction(
                &doc.edit,
                doc.frames,
                a[3].parse()?,
                a[4].parse()?,
                [a[5].parse()?, a[6].parse()?, a[7].parse()?, a[8].parse()?],
            )?;
            Ok(())
        }),
        (Some("board"), 3 | 4) => mutate(p(1), Action::Edit(&a[0]), |doc| {
            ensure!(a[2].parse::<u64>()? == doc.revision, "Revision mismatch");
            let target = a
                .get(3)
                .map(|v| v.parse::<f32>())
                .transpose()?
                .unwrap_or(0.71);
            doc.edit = rosmo::pov::board(doc.clip()?.as_ref(), &doc.edit, target, |_| true)?;
            Ok(())
        }),
        (
            Some(cmd @ ("track" | "add-track" | "recover-track" | "pin-track" | "retrack")),
            8..=15,
        ) => mutate(p(1), Action::Edit(cmd), |doc| {
            ensure!(a[2].parse::<u64>()? == doc.revision, "Revision mismatch");
            let seed = a[3].parse()?;
            let (tool, selection) = selection(cmd, &a[4..])?;
            let clip = doc.clip()?;
            let e = &doc.edit;
            let t = tool.run(&clip, e, e.start..e.end, seed, selection, |_| true)?;
            tool.install(&mut doc.edit, t)
        }),
        (Some("sheet"), 3 | 4) => {
            let doc = Project::open(p(1))?;
            let c = doc.clip()?;
            let count = a
                .get(3)
                .map(|n| n.parse::<usize>())
                .transpose()?
                .unwrap_or(12);
            let sheet = media::sheet(&c, &doc.edit, doc.lut()?.as_deref(), count, p(2))?;
            Ok(json!({"revision":doc.revision,"output":p(2),"fps":c.fps,"sheet":sheet}))
        }
        (Some("scout"), 7) => {
            let doc = Project::open(p(1))?;
            let f = a[2].parse::<usize>()?;
            ensure!(
                (doc.edit.start..doc.edit.end).contains(&f),
                "Frame outside trim"
            );
            let view = scout_view(&a[3..6])?;
            let mut e = doc.edit.clone();
            track::scout(&mut e, view)?;
            media::snapshot(doc.clip()?.as_ref(), &e, doc.lut()?.as_deref(), f, p(6))?;
            Ok(json!({"frame":f,"output":p(6),"revision":doc.revision,"view":view}))
        }
        (Some("still"), 4) => {
            let doc = Project::open(p(1))?;
            let c = doc.clip()?;
            let f = a[2].parse::<usize>()?;
            ensure!(f < c.frames, "Frame outside source");
            media::snapshot(&c, &doc.edit, doc.lut()?.as_deref(), f, p(3))?;
            Ok(json!({"frame":f,"output":p(3),"revision":doc.revision}))
        }
        (Some("export"), 3) => render(&Project::open(p(1))?, p(2), None),
        (Some("export"), 5) if a[3] == "--background" => spawn(p(1), p(2), p(4)),
        (Some("_worker"), 3) => render(
            &Project::open(&p(1).join("project.json"))?,
            p(2),
            Some(p(1)),
        ),
        (Some("status" | "cancel"), 2) => {
            let dir = PathBuf::from(&a[1]);
            let mut v: Value = project::read(&dir.join("status.json"))?;
            if a[0] == "cancel" && matches!(v["state"].as_str(), Some("queued" | "running")) {
                fs::File::options()
                    .create(true)
                    .write(true)
                    .truncate(false)
                    .open(dir.join("cancel"))?;
                v["cancel_requested"] = true.into();
            }
            Ok(v)
        }
        _ => bail!("Unknown command or argument count. See rosmo agent schema"),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    note: Option<String>,
    revision: u64,
    ops: Vec<Value>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    source: Option<PathBuf>,
    project: Option<PathBuf>,
    index: Option<usize>,
    start: Option<usize>,
    end: Option<usize>,
}

pub(crate) fn segment(c: &media::Clip, e: Edit) -> Segment {
    Segment {
        source: c.path.clone(),
        fps: c.fps,
        frames: c.frames,
        start: e.start,
        end: e.end,
        has_audio: c.has_audio,
        speed: 1.,
        curve: vec![],
        volume: if c.has_audio && e.audio {
            e.sound.original.min(200.)
        } else {
            0.
        },
        edit: e.into(),
        join: Default::default(),
    }
}
fn timeline(root: &Path, args: &[String]) -> Result<Value> {
    let root = root.canonicalize()?;
    let mut t = Timeline::open(&root)?;
    let parts: Vec<_> = args.iter().map(String::as_str).collect();
    match parts.as_slice() {
        [] | ["show"] => {}
        ["keyframes", index, first, last] => {
            let c = t
                .clips
                .get(index.parse::<usize>()?)
                .context("Invalid shot")?;
            let mut e = (*c.edit).clone();
            t.output.apply(&mut e);
            let block = e.copy_keys(c.start..c.end, c.fps, first.parse()?, last.parse()?)?;
            return Ok(json!({"revision":t.revision,"block":block}));
        }
        ["srt", path] => {
            let count = t.write_srt(Path::new(path))?;
            return Ok(json!({"revision":t.revision,"captions":count,"output":path}));
        }
        ["gaps"] => {
            return Ok(json!({"revision":t.revision,"clock":"output","gaps":t.tracking_gaps()}));
        }
        ["query", ..] => return query(&t, &args[1..]),
        ["review", path] | ["review", path, _] => {
            return rosmo::review::sheet(
                &t,
                Path::new(path),
                parts.get(2).copied().unwrap_or("6"),
                0,
            );
        }
        ["verify", path] | ["verify", path, "--decode"] => {
            let audio = t.clips.iter().any(|c| c.volume > 0.)
                || t.audio_layers()
                    .any(|m| m.audible(0., t.total() as f64 / t.fps));
            return rosmo::review::verify(&t, Path::new(path), audio, parts.len() == 3);
        }
        ["diff"] | ["diff", "redo"] => {
            return history::diff(&Timeline::path(&root), t.revision, parts.len() == 2);
        }
        ["history"] => {
            return Ok(history::inspect(&Timeline::path(&root), t.revision)?.summary(t.revision));
        }
        ["undo" | "redo", rev] => {
            ensure!(rev.parse::<u64>()? == t.revision, "Revision mismatch");
            t.save_action(
                &root,
                if parts[0] == "undo" {
                    Action::Undo
                } else {
                    Action::Redo
                },
            )?;
        }
        [
            cmd @ ("track" | "add-track" | "recover-track" | "pin-track" | "retrack"),
            rev,
            shot,
            frame,
            ..,
        ] => {
            ensure!(
                rev.parse::<u64>()? == t.revision,
                "Timeline revision mismatch"
            );
            let (tool, selection) = selection(cmd, &args[4..])?;
            t.track_with(shot.parse()?, frame.parse()?, tool, selection, |_| true)?;
            t.save_action(&root, Action::Edit(tool.name()))?;
        }
        ["scout", shot, frame, _, _, _, output] => {
            let i = shot.parse()?;
            let f = frame.parse()?;
            let seed = t.track_seed(i, f)?;
            let view = scout_view(&args[3..6])?;
            let e = std::sync::Arc::make_mut(&mut t.clips[i].edit);
            t.output.apply(e);
            track::scout(e, view)?;
            t.still(f, Path::new(output))?;
            return Ok(
                json!({"frame":seed,"output_frame":f,"index":i,"output":output,"revision":t.revision,"view":view}),
            );
        }
        ["inspect"] => return Ok(serde_json::to_value(t)?),
        ["camera", frame] | ["camera", frame, _] => {
            let output_frame = frame.parse()?;
            let preferred = parts.get(2).map(|s| s.parse::<usize>()).transpose()?;
            let (index, source) = t
                .locate(output_frame, preferred.unwrap_or(usize::MAX))
                .context("Frame outside sequence")?;
            ensure!(
                preferred.is_none_or(|i| i == index),
                "Selected clip outside playhead"
            );
            let cut = &t.clips[index];
            let mut e = (*cut.edit).clone();
            t.output.apply(&mut e);
            let start = t.spans()[index].start;
            e.transition = t.camera_transition(index, output_frame - start);
            let actual = if e.bank > 0. {
                e.framed(&media::Clip::load(&cut.source)?.rig, source)
            } else {
                e.effected(source, e.at(source))
            };
            let keys: Vec<_> = cut
                .visible_keys()
                .iter()
                .map(|k| json!({"frame":k.0,"output_frame":start+cut.local_frame(k.0,t.fps)}))
                .collect();
            return Ok(
                json!({"revision":t.revision,"index":index,"output_frame":output_frame,"caption":t.caption(output_frame),"captions_visible":t.captions_visible(),"frame":source,"speed":cut.speed_at(source as f64),"camera":e.at(source),"render_camera":actual,"connection":e.connection(source),"connections":e.connections,"render_curvature":e.render_curvature(source),"effect":e.effect_at(source),"transition":e.transition,"level":e.level,"flow":e.flow,"bank":e.bank,"keys":keys,"tracked":e.tracking.is_some(),"subjects":subjects(&e),"follow":e.nearby(source).map(|tr|json!({"active":tr.contains(source),"handoff":tr.handoff,"mode":tr.mode,"ease_seconds":tr.ease_seconds,"start":tr.start,"end":tr.end,"smooth":tr.smooth,"offset":tr.offset,"box":tr.overlay_at(&e,source,actual),"gaps":tr.gaps(cut.start,cut.end)}))}),
            );
        }
        ["edit", path] => {
            let batch: Batch = if *path == "-" {
                serde_json::from_reader(std::io::stdin().take(8_000_000))?
            } else {
                project::read(Path::new(path))?
            };
            ensure!(t.revision == batch.revision, "Timeline revision mismatch");
            ensure!(!batch.ops.is_empty(), "No timeline operations");
            let folder = Folder::open(&root, &[])?;
            let label = batch
                .ops
                .iter()
                .filter_map(|o| o["op"].as_str())
                .take(6)
                .collect::<Vec<_>>()
                .join(" + ");
            for mut op in batch.ops {
                if op["op"] == "add" {
                    op.as_object_mut().unwrap().remove("op");
                    let a: Add = serde_json::from_value(op)?;
                    let (c, e) = match (a.source, a.project) {
                        (Some(path), None) => {
                            let source = root.join(path).canonicalize()?;
                            ensure!(
                                folder.videos.contains(&source),
                                "Add the source to the project folder first"
                            );
                            let c = media::Clip::load(&source)?;
                            let e = crate::state::read_edit(Some(&root), &source, c.frames)?;
                            (c, e)
                        }
                        (None, Some(path)) => {
                            let doc = Project::open(&path)?;
                            ensure!(
                                folder.videos.contains(&doc.source),
                                "Link the project source first"
                            );
                            (doc.clip()?, doc.edit)
                        }
                        _ => bail!("Provide either source or project"),
                    };
                    let mut cut = segment(&c, e);
                    cut.start = a.start.unwrap_or(cut.start);
                    cut.end = a.end.unwrap_or(cut.end);
                    t.insert(a.index.unwrap_or(t.clips.len()), cut)?;
                } else {
                    let change: Change = serde_json::from_value(op)?;
                    t.change(change)?;
                }
            }
            t.save_action(&root, Action::Edit(batch.note.as_deref().unwrap_or(&label)))?;
        }
        ["still", frame, out] => {
            t.still(frame.parse()?, Path::new(out))?;
            return Ok(json!({"output":out,"revision":t.revision}));
        }
        ["export", rest @ ..] => {
            ensure!(t.total() > 0, "Empty timeline");
            let (out, job) = match rest {
                [] => (None, None),
                [out] if *out != "--background" => (Some(*out), None),
                ["--background", dir] => (None, Some(*dir)),
                [out, "--background", dir] => (Some(*out), Some(*dir)),
                _ => bail!("Expected export [OUTPUT.mp4] [--background JOB_DIRECTORY]"),
            };
            let out = match out {
                Some(p) => PathBuf::from(p),
                None => Folder::output(&root, Path::new("Timeline"), None)?,
            };
            if let Some(j) = job {
                return queue(&t, t.revision, t.total(), &out, Path::new(j), "_sequence");
            }
            return run_export(t.revision, t.total(), &out, None, |progress| {
                t.export(&out, progress)
            });
        }
        _ => bail!("See rosmo agent schema for timeline operations"),
    }
    let clips:Vec<_>=t.clips.iter().zip(t.spans()).enumerate().map(|(index,(c,s))|json!({"index":index,"source":c.source,"fps":c.fps,"speed":c.curve.is_empty().then_some(c.speed),"curve":c.curve,"marks":c.visible_marks(),"effects":c.edit.effects,"keys":c.visible_keys().len(),"easing":c.edit.easing,"connections":c.edit.connections,"blur":c.edit.blur,"trim":[c.start,c.end],"range":[s.start,s.end],"transition":c.join,"tracked":c.edit.tracking.is_some(),"subjects":subjects(&c.edit),"has_audio":c.has_audio,"volume":c.volume})).collect();
    Ok(
        json!({"revision":t.revision,"frames":t.total(),"fps":t.fps,"duration":t.total() as f64/t.fps,"clips":clips,"captions":t.captions,"captions_visible":t.captions_visible(),"marks":t.marks,"markers":t.markers(),"music":t.music,"audio_layers":t.audio_layers().collect::<Vec<_>>(),"output":t.output,"dimensions":t.output.edit().dimensions(false)}),
    )
}
