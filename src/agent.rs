//! Machine interface. One JSON response on stdout, diagnostics on stderr.
use anyhow::{Context, Result, bail, ensure};
use rosmo::{
    edit::Edit,
    extensions,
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
        "api":1,"prefix":"rosmo agent","commands":[
            "new NAME","folder DIRECTORY [VIDEO ...]","recent","cut DIRECTORY VIDEO PROJECT.rosmo",
            "init INPUT.OSV PROJECT","inspect PROJECT","summary PROJECT [FRAME]","validate PROJECT","edit PROJECT PATCH.json|-",
            "track PROJECT REVISION SEED LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]",
            "sheet PROJECT OUTPUT.png [COUNT]","still PROJECT FRAME OUTPUT.png","export PROJECT OUTPUT.mp4 [--background JOB_DIRECTORY]",
            "status JOB_DIRECTORY","cancel JOB_DIRECTORY"
        ],
        "patch_example":{"revision":0,"preset":"reels","set":{"start":0,"end":60,"color":{"profile":1,"mix":65},"hardware":true},"keyframe":{"frame":0,"camera":[0,0,0,48]}},
        "patch":{"revision":"required","preset":["tiktok","reels","landscape","panorama"],"look":"optional .rosmolook path","track_file":"optional .rosmotrack path","follow":"optional start, end, smooth (0-100), offset [pan, tilt] on active track","set":"partial edit object, arrays replace whole arrays, tracking accepts null to clear","keyframe":"upsert one frame and camera"},
        "edit":Edit::new(120),"units":{"start":"inclusive frame","end":"exclusive frame","camera":["yaw degrees","pitch degrees","roll degrees","horizontal field of view degrees"],"track":"normalized XY corners in the uncropped monitor","audio":"seconds","file_paths":"resolved from current working directory"},
        "fields":{"format":["16:9","9:16","1:1","360"],"size":["720","1080","2160","1440"],"level":["off","horizon","lock"],"quality":["draft","balanced","master"],"grade":["exposure EV","contrast","saturation","warmth","tint","shadows","highlights"],"tone":["blacks","whites","gamma","vibrance","hue"],"color.input":["legacy","Rec.709","sRGB"],"color.profile":["neutral","alpine","film","mono"],"color.bands":"Red, yellow, green, cyan, blue, magenta. Each is [hue degrees, saturation, luminance]"},
        "background":"Use a new job directory. Status contains state, completed and total. Terminal states are done, canceled and failed. Jobs use a snapshot of the edit.",
    })
}
fn summary(p: &Project) -> Value {
    json!({"revision":p.revision,"frames":p.frames,"trim":[p.edit.start,p.edit.end],"dimensions":p.edit.dimensions(false),"source":p.source})
}
fn mutate(path: &Path, op: impl FnOnce(&mut Project) -> Result<()>) -> Result<Value> {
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
    p.revision = p.revision.checked_add(1).context("Revision overflow")?;
    project::write(path, &p, true)?;
    Ok(summary(&p))
}
fn render(p: &Project, output: &Path, job: Option<&Path>) -> Result<Value> {
    let total = p.edit.end - p.edit.start;
    let started = Instant::now();
    let status = |state: &str, n: usize, err: Option<String>| -> Result<Value> {
        let v = json!({"state":state,"revision":p.revision,"output":output,"completed":n,"total":total,"elapsed":started.elapsed().as_secs_f64(),"error":err});
        if let Some(j) = job {
            project::write(&j.join("status.json"), &v, true)?;
        }
        Ok(v)
    };
    let mut n = 0;
    let mut run = || -> Result<()> {
        status("running", 0, None)?;
        let c = p.clip()?;
        let lut = p.lut()?;
        let mut last = Instant::now();
        media::export(&c, &p.edit, lut.as_deref(), output, |i| {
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
    let out = std::path::absolute(out)?;
    ensure!(
        !out.exists() && out.parent().is_some_and(Path::is_dir),
        "Choose a new output path in an existing directory"
    );
    fs::create_dir(job).context("Choose a new job directory")?;
    let dir = job.canonicalize()?;
    project::write(&dir.join("project.json"), &p, false)?;
    let state = json!({"state":"queued","job":dir,"output":out,"revision":p.revision,"completed":0,"total":p.edit.end-p.edit.start});
    project::write(&dir.join("status.json"), &state, false)?;
    let mut cmd = Command::new(std::env::current_exe()?);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let child = cmd
        .args(["agent", "_worker"])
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
pub fn run(a: &[String]) -> Result<Value> {
    let p = |i: usize| Path::new(&a[i]);
    match (a.first().map(String::as_str), a.len()) {
        (None, _) | (Some("schema" | "--help"), 1) => Ok(schema()),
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
            v["keys"] = e.keys.len().into();
            v["color"] = json!(e.color);
            v["tracking"]=e.tracking.as_ref().map_or(Value::Null,|t|{
                let estimated=(t.start.max(e.start)..t.end.min(e.end)).filter(|&i|t.estimated(i)).count();
                json!({"start":t.start,"end":t.end,"smooth":t.smooth,"offset":t.offset,"estimated_in_trim":estimated,"box":t.overlay(e,frame)})
            });
            Ok(v)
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
        (Some("edit"), 3) => mutate(p(1), |doc| {
            let patch = if a[2] == "-" {
                serde_json::from_reader(std::io::stdin().take(8_000_000))?
            } else {
                project::read(p(2))?
            };
            let c = doc.clip()?;
            doc.apply(&c, patch)
        }),
        (Some("track"), 8 | 9) => mutate(p(1), |doc| {
            ensure!(a[2].parse::<u64>()? == doc.revision, "Revision mismatch");
            let c = doc.clip()?;
            let seed = a[3].parse::<usize>()?;
            let b = [
                a[4].parse::<f32>()?,
                a[5].parse()?,
                a[6].parse()?,
                a[7].parse()?,
            ];
            ensure!(
                b.iter().all(|x| (0.0..=1.).contains(x))
                    && b[0] < b[2]
                    && b[1] < b[3]
                    && (doc.edit.start..doc.edit.end).contains(&seed),
                "Invalid seed or box"
            );
            let model = a
                .get(8)
                .map(|path| extensions::Model::load(Path::new(path)))
                .transpose()?;
            doc.edit.tracking = Some(track::follow(&c, &doc.edit, seed, b, model, |_| true)?);
            Ok(())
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
