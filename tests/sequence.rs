use rosmo::{edit::Edit, sequence::*};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn segment(fps: f64, frames: usize) -> Segment {
    Segment {
        fps,
        frames,
        source: "clip.osv".into(),
        start: 0,
        end: frames,
        edit: Edit::new(frames).into(),
        has_audio: true,
        speed: 1.,
        volume: 100.,
        join: Join::default(),
    }
}
#[test]
fn split_is_frame_stable_at_mixed_rates() {
    let mut t = Timeline::default();
    t.insert(0, segment(30., 60)).unwrap();
    t.insert(1, segment(24., 48)).unwrap();
    t.change(Change::Transition {
        index: 0,
        kind: Kind::Dissolve,
        frames: 10,
    })
    .unwrap();
    assert_eq!(t.total(), 110);
    t.change(Change::Split {
        index: 1,
        frame: 23,
    })
    .unwrap();
    assert_eq!(t.total(), 110);
    assert_eq!(t.clips[1].end, t.clips[2].start);
    t.change(Change::Move { index: 0, to: 2 }).unwrap();
    assert_eq!(t.clips[0].join.frames, 10);
    t.change(Change::Remove { index: 2 }).unwrap();
    assert!(
        t.change(Change::Transition {
            index: 1,
            kind: Kind::Wipe,
            frames: 4
        })
        .is_err()
    );
}
#[test]
fn revision_and_relative_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut t = Timeline::open(root).unwrap();
    let mut stale = t.clone();
    let mut c = segment(30., 100);
    c.source = root.join("clip.osv");
    t.insert(0, c).unwrap();
    t.save(root).unwrap();
    assert!(stale.save(root).is_err());
    assert!(
        !fs::read_to_string(Timeline::path(root))
            .unwrap()
            .contains(root.to_str().unwrap())
    );
    assert_eq!(
        Timeline::open(root).unwrap().clips[0].source,
        root.join("clip.osv")
    );
}

#[test]
#[ignore = "Requires FFmpeg"]
fn sequence_cli() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let run = |args: &[&str], body: Option<Value>, ok: bool| {
        let mut p = Command::new(env!("CARGO_BIN_EXE_rosmo"))
            .current_dir(root)
            .args(["agent", "timeline", "."])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(body) = body {
            p.stdin
                .take()
                .unwrap()
                .write_all(body.to_string().as_bytes())
                .unwrap();
        }
        let out = p.wait_with_output().unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.success(), ok, "{v}");
        v
    };
    let ff = |args: &[&str]| {
        let out = rosmo::media::tool("ffmpeg")
            .args(["-v", "error"])
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    for (name, color, rate) in [("first.mp4", "red", 24), ("second.mp4", "blue", 30)] {
        ff(&[
            "-f",
            "lavfi",
            "-i",
            &format!("color={color}:size=320x180:rate={rate}:duration=1"),
            "-c:v",
            "libx264",
            name,
        ]);
    }
    ff(&["-f", "lavfi", "-i", "sine=duration=3", "music.wav"]);
    let edit = ["edit", "-"];
    let batch = json!({"revision":0,"ops":[{"op":"add","source":"first.mp4"},{"op":"add","source":"second.mp4"},
        {"op":"split","index":0,"frame":12},{"op":"move","index":2,"to":1},{"op":"trim","index":2,"end":21},
        {"op":"transition","index":0,"kind":"dissolve","frames":5},{"op":"transition","index":1,"kind":"dip","frames":3},
        {"op":"music","path":"music.wav","start":0.25,"duration":1.0,"offset":0.1,"fade_out":0.1},
        {"op":"output","size":0,"quality":0}]});
    let report = run(&edit, Some(batch.clone()), true);
    assert_eq!(report["frames"], 37);
    run(&edit, Some(batch), false);
    run(
        &edit,
        Some(
            json!({"revision":1,"ops":[{"op":"remove","index":2},{"op":"split","index":0,"frame":99}]}),
        ),
        false,
    );
    assert_eq!(run(&[], None, true), report);
    let camera = run(&["camera", "8", "1"], None, true);
    assert_eq!(camera["frame"], 1);
    run(
        &edit,
        Some(json!({"revision":1,"ops":[
           {"op":"camera_move","index":0,"kind":"push_in"},
           {"op":"keyframe","index":1,"frame":1,"camera":[0,-5,0,85]},
           {"op":"move_keyframe","index":1,"frame":1,"to":2}
        ]})),
        true,
    );
    let frame = run(&["camera", "9", "1"], None, true);
    assert_eq!(frame["keys"][0]["frame"], 2);
    assert_eq!(frame["camera"][3], 85.);
    run(
        &edit,
        Some(json!({"revision":2,"ops":[
            {"op":"remove_keyframe","index":1,"frame":2},
            {"op":"keyframe","index":0,"frame":12}
        ]})),
        false,
    );
    assert_eq!(run(&["camera", "9", "1"], None, true), frame);
    run(&["still", "8", "mix.png"], None, true);
    let out = run(&["export"], None, true);
    assert_eq!(out["completed"], 37);
    let file = out["output"].as_str().unwrap();
    run(&["export", file], None, false);
    let check = run(&["verify", file, "--decode"], None, true);
    assert_eq!(check["ok"], true, "{check}");
    let sheet = run(&["review", "shots.png", "cuts"], None, true);
    assert_eq!(sheet["samples"][2][1].as_array().unwrap().len(), 2);
    run(&["review", "shots.png", "cuts"], None, false);
    run(&["review", "bad.png", "at=37"], None, false);
    run(
        &edit,
        Some(json!({"revision":2,"ops":[{"op":"grade","index":0,"exposure":4}]})),
        false,
    );
    let batch = json!({"revision":2,"note":"Match snow","ops":[
       {"op":"grade","index":0,"exposure":0.5,"contrast":10},
       {"op":"copy_color","index":1,"from":0},
       {"op":"duplicate","index":1}
    ]});
    run(&edit, Some(batch), true);
    let q = run(
        &["query", "/clips/1/edit/grade/0", "/clips/1/edit/keys/0/0"],
        None,
        true,
    );
    assert_eq!(q["values"]["/clips/1/edit/grade/0"], 0.5);
    assert_eq!(q["values"]["/clips/1/edit/keys/0/0"], 2);
    assert_eq!(run(&["diff"], None, true)["action"], "Match snow");
    assert_eq!(run(&["history"], None, true)["undo"][0][1], "Match snow");
    assert_eq!(run(&["verify", file], None, true)["ok"], false);
    run(&["undo", "2"], None, false);
    assert_eq!(run(&["undo", "3"], None, true)["frames"], 37);
    assert_eq!(run(&["diff", "redo"], None, true)["snapshot"], 3);
    assert_eq!(run(&["redo", "4"], None, true)["revision"], 5);
    let pixels = ff(&[
        "-i",
        file,
        "-vf",
        "scale=1:1",
        "-pix_fmt",
        "rgb24",
        "-f",
        "rawvideo",
        "-",
    ]);
    assert_eq!(pixels.len(), 37 * 3);
    assert!(
        pixels[0] > 200
            && pixels[9 * 3] > 80
            && pixels[9 * 3 + 2] > 80
            && pixels[16 * 3 + 2] > 200
            && pixels[29 * 3] < 18
            && pixels[36 * 3] > 200
    );
    let pcm = ff(&["-i", file, "-ar", "48000", "-ac", "1", "-f", "s16le", "-"]);
    let peak = |a: usize, b: usize| {
        pcm[a * 2..b * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| i16::from_le_bytes([x[0], x[1]]).unsigned_abs())
            .max()
            .unwrap()
    };
    assert!(peak(0, 9000) < 30 && peak(15000, 30000) > 500 && peak(64000, 70000) < 30);
}

#[test]
fn retiming_and_snapshot_isolation() {
    let mut t = Timeline::default();
    t.insert(0, segment(30., 120)).unwrap();
    let mut old = serde_json::to_value(&t).unwrap();
    for key in ["easing", "blur"] {
        old["clips"][0]["edit"].as_object_mut().unwrap().remove(key);
    }
    old["clips"][0].as_object_mut().unwrap().remove("speed");
    let t: Timeline = serde_json::from_value(old).unwrap();
    assert_eq!(t.clips[0].speed, 1.);
    assert_eq!(t.clips[0].edit.blur, 0);
    assert_eq!(t.clips[0].edit.easing, 0);
    for speed in [0.25, 0.5, 0.75, 1., 1.5, 2., 8.] {
        let mut t = t.clone();
        t.change(Change::Speed { index: 0, speed }).unwrap();
        let total = t.total();
        assert_eq!(total, (120. / speed).round() as usize);
        let c = &t.clips[0];
        let frames: Vec<_> = (0..total).map(|n| c.source_frame(n, t.fps)).collect();
        assert!(frames.windows(2).all(|p| p[0] <= p[1] && p[1] < 120));
        if speed == 0.25 {
            assert_eq!(&frames[..5], &[0, 0, 0, 0, 1]);
        }
        t.change(Change::Split {
            index: 0,
            frame: 60,
        })
        .unwrap();
        assert_eq!(t.total(), total);
        assert_eq!(t.clips[1].speed, speed);
        t.change(Change::Motion {
            index: 1,
            easing: Some(3),
            blur: Some(2),
        })
        .unwrap();
        assert_eq!(t.clips[0].edit.blur, 0);
        assert_eq!(t.clips[1].edit.blur, 2);
    }
    for speed in [0., -1., 0.249, 8.1, f64::NAN] {
        assert!(t.clone().change(Change::Speed { index: 0, speed }).is_err());
    }
    let mut t = t.clone();
    t.insert(1, segment(60., 120)).unwrap();
    t.change(Change::Speed {
        index: 1,
        speed: 0.5,
    })
    .unwrap();
    assert_eq!(t.total(), 240);
    t.change(Change::Transition {
        index: 0,
        kind: Kind::Dip,
        frames: 12,
    })
    .unwrap();
    assert!(
        t.change(Change::Speed {
            index: 1,
            speed: 8.
        })
        .is_err()
    );
}

#[test]
#[ignore = "Requires ROSMO_TEST_CLIP"]
fn monitor_reuse() -> anyhow::Result<()> {
    use rosmo::{composite::Mixer, media::Clip};
    use std::time::Instant;
    let path = std::env::var_os("ROSMO_TEST_CLIP").unwrap();
    let clip = Clip::load(path.as_ref())?;
    let mut c = segment(clip.fps, clip.frames);
    c.source = path.into();
    let mut doc = Timeline::default();
    doc.insert(0, c)?;
    let dims = (2560, 1440);
    let mut mixer = Mixer::default();
    let expected = mixer.frame(&doc, 24, dims)?;
    for reuse in [false, true] {
        let mut elapsed = std::time::Duration::ZERO;
        for gain in 1..=6 {
            let mut next = doc.clone();
            next.change(Change::Volume {
                index: 0,
                volume: gain as f32,
            })
            .unwrap();
            let started = Instant::now();
            if reuse {
                mixer.update(&doc, &next);
            } else {
                mixer = Mixer::default();
            }
            let got = mixer.frame(&next, 24, dims)?;
            elapsed += started.elapsed();
            assert!(expected == got);
            doc = next;
        }
        eprintln!("six 1440p volume edits reuse={reuse} {elapsed:?}");
    }
    mixer.frame(&doc, 25, dims)?;
    assert!(expected == mixer.frame(&doc, 24, dims)?);
    let mut next = doc.clone();
    std::sync::Arc::make_mut(&mut next.clips[0].edit).camera[0] += 65.;
    mixer.update(&doc, &next);
    assert!(expected != mixer.frame(&next, 24, dims)?);
    Ok(())
}

#[test]
#[ignore = "Requires FFmpeg"]
fn retimed_camera_audio_preserves_pitch() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let output = rosmo::media::tool("ffmpeg")
        .current_dir(root)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=320x180:r=12:d=2",
            "-f",
            "lavfi",
            "-i",
            "sine=f=440:d=2:r=48000",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            "tone.mp4",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rosmo"))
            .current_dir(root)
            .args(["agent", "timeline", "."])
            .args(args)
            .output()
            .unwrap()
    };
    let batch = json!({"revision":0,"ops":[{"op":"add","source":"tone.mp4"},{"op":"split","index":0,"frame":12},
    {"op":"speed","index":0,"speed":0.5},{"op":"speed","index":1,"speed":2.0},{"op":"motion","index":0,"blur":2,"easing":1},{"op":"output","size":0,"quality":0}]});
    fs::write(root.join("patch.json"), batch.to_string()).unwrap();
    let result = cli(&["edit", "patch.json"]);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["frames"], 30, "{report}");
    assert_eq!(report["clips"][0]["blur"], 2);
    let result = cli(&["export", "retime.mp4"]);
    assert!(result.status.success(), "{result:?}");
    let audio = rosmo::media::tool("ffmpeg")
        .current_dir(root)
        .args([
            "-v",
            "error",
            "-i",
            "retime.mp4",
            "-ar",
            "48000",
            "-ac",
            "1",
            "-f",
            "s16le",
            "-",
        ])
        .output()
        .unwrap()
        .stdout;
    let samples = audio
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i16::from_le_bytes(b))
        .collect::<Vec<_>>();
    assert!(samples.len().abs_diff(120000) < 1024);
    for start in [24000, 100800] {
        let n = samples[start..start + 12000]
            .windows(2)
            .filter(|v| v[0] < 0 && v[1] >= 0)
            .count();
        assert!(n.abs_diff(110) < 4, "{} Hz", n * 4);
    }
}

#[test]
fn sequence_camera_keys_follow_source_time_and_protect_other_shots() {
    let mut t = Timeline::default();
    t.insert(0, segment(30., 180)).unwrap();
    t.change(Change::Split {
        index: 0,
        frame: 90,
    })
    .unwrap();
    t.change(Change::Speed {
        index: 1,
        speed: 0.5,
    })
    .unwrap();
    t.change(Change::Transition {
        index: 0,
        kind: Kind::Dissolve,
        frames: 10,
    })
    .unwrap();
    assert_eq!(t.locate(82, 0), Some((0, 82)));
    assert_eq!(t.locate(82, 1), Some((1, 91)));
    assert_eq!(t.locate(260, 1), None);
    let cam = [70., -15., 0., 85.];
    let key = |frame, radius| Change::Keyframe {
        index: 1,
        frame,
        camera: Some(cam),
        radius,
    };
    t.change(key(120, Some(15))).unwrap();
    assert!(t.clips[0].edit.keys.is_empty());
    let shot = &t.clips[1];
    assert_eq!(
        shot.visible_keys().iter().map(|k| k.0).collect::<Vec<_>>(),
        [105, 120, 135]
    );
    assert_eq!(shot.edit.at(120), cam);
    assert_eq!(shot.local_frame(120, t.fps), 60);
    assert!(t.change(key(89, None)).is_err());
    assert!(
        t.change(Change::MoveKeyframe {
            index: 1,
            frame: 120,
            to: 135
        })
        .is_err()
    );
    t.change(Change::MoveKeyframe {
        index: 1,
        frame: 120,
        to: 124,
    })
    .unwrap();
    assert_eq!(t.clips[1].edit.at(124), cam);
    t.change(Change::RemoveKeyframe {
        index: 1,
        frame: 124,
    })
    .unwrap();
    assert_eq!(t.clips[1].edit.at(124), Edit::new(180).camera);
    t.output.format = 3;
    assert!(t.change(key(122, None)).is_err());
}

#[test]
fn moves_and_camera_sampling_preserve_vertical_crop() {
    for kind in [
        CameraMove::PanLeft,
        CameraMove::PanRight,
        CameraMove::PushIn,
        CameraMove::PullOut,
    ] {
        let mut t = Timeline::default();
        let mut c = segment(60., 300);
        c.start = 30;
        c.speed = 2.;
        std::sync::Arc::make_mut(&mut c.edit).smooth_pov();
        t.insert(0, c).unwrap();
        t.output.format = 1;
        let original = t.clips[0].edit.clone();
        let op = Change::CameraMove { index: 0, kind };
        t.change(op.clone()).unwrap();
        assert!(t.change(op).is_err());
        assert!(original.keys.is_empty());
        let shot = &t.clips[0];
        let keys = shot.visible_keys();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].0, 31);
        assert_eq!(keys[1].0, 299);
        assert_ne!(keys[0].1, keys[1].1);
        let mut path = (*original).clone();
        path.set_camera(260, [10., 10., 0., 105.], true);
        path.set_camera(35, original.camera, true);
        let mut rendered = path.clone();
        rendered.portrait();
        for i in 0..300 {
            assert_eq!(path.portrait_at(i), rendered.at(i));
        }
    }
}

#[test]
fn tracked_snapshot_requires_explicit_conversion() {
    let mut t = Timeline::default();
    let mut c = segment(30., 60);
    std::sync::Arc::make_mut(&mut c.edit).tracking = Some(rosmo::track::Track::world(
        0,
        vec![[15., 0., 1., 1.]; 60],
        30.,
    ));
    let original = c.edit.clone();
    t.insert(0, c).unwrap();
    let op = Change::Keyframe {
        index: 0,
        frame: 10,
        camera: None,
        radius: None,
    };
    assert!(t.change(op.clone()).is_err());
    t.change(Change::BakeTrack { index: 0 }).unwrap();
    assert!(t.clips[0].edit.tracking.is_none());
    assert_eq!(t.clips[0].edit.at(10), original.at(10));
    assert!(original.tracking.is_some());
    t.change(op).unwrap();
}

#[test]
#[ignore = "Requires ROSMO_TEST_CLIP"]
fn straight_cuts_keep_seam_history_and_apply_the_new_camera() -> anyhow::Result<()> {
    use rosmo::{composite::Mixer, media::Clip};
    let path = std::env::var_os("ROSMO_TEST_CLIP").unwrap();
    let clip = Clip::load(path.as_ref())?;
    let mut c = segment(clip.fps, clip.frames);
    c.source = path.into();
    let mut t = Timeline::default();
    t.insert(0, c)?;
    let mut split = t.clone();
    split.change(Change::Split { index: 0, frame: 4 })?;
    split.change(Change::Split { index: 1, frame: 8 })?;
    split.change(Change::Keyframe {
        index: 2,
        frame: 8,
        camera: Some([90., 0., 0., 95.]),
        radius: None,
    })?;
    let mut whole = Mixer::default();
    let mut cut = Mixer::default();
    for f in 0..10 {
        let a = whole.frame(&t, f, (640, 360))?;
        let b = cut.frame(&split, f, (640, 360))?;
        assert_eq!(a == b, f < 8, "frame {f}");
    }
    Ok(())
}

#[test]
fn repeated_samples_skip_only_steady_shots() {
    let mut t = Timeline::default();
    let mut c = segment(30., 40);
    c.speed = 0.25;
    t.insert(0, c.clone()).unwrap();
    assert_eq!(
        (1..160).filter(|&f| t.repeated_sample(f - 1, f)).count(),
        120
    );
    t.insert(1, c).unwrap();
    t.change(Change::Transition {
        index: 0,
        kind: Kind::Dissolve,
        frames: 8,
    })
    .unwrap();
    assert!(!(152..=160).any(|f| t.repeated_sample(f - 1, f)));
    assert!(t.repeated_sample(160, 161));
    t.change(Change::Duplicate { index: 0 }).unwrap();
    assert_eq!(t.clips[0].join.frames, 0);
    assert_eq!(t.clips[1].join.frames, 8);
}

#[test]
fn decoder_grid_checks_forward_cuts() {
    let mut a = segment(30., 80);
    a.end = 20;
    let mut b = segment(30., 80);
    b.start = 21;
    assert!(a.stream_into(&b, 30.));
    b.speed = 0.5;
    assert!(a.stream_into(&b, 30.));
    b.start = 19;
    assert!(!a.stream_into(&b, 30.));
    b.start = 40;
    assert!(!a.stream_into(&b, 30.));
    b.start = 21;
    b.speed = 2.;
    assert!(!a.stream_into(&b, 30.));
    b.speed = 1.;
    b.source = "different.osv".into();
    assert!(!a.stream_into(&b, 30.));
}

#[test]
fn undo_is_revisioned_bounded_and_checks_snapshot_integrity() -> anyhow::Result<()> {
    use rosmo::history::{self, Action};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let path = Timeline::path(root);
    let mut t = Timeline::default();
    let mut c = segment(30., 70);
    c.source = root.join("here.osv");
    t.insert(0, c)?;
    t.save(root)?;
    let mut stale = t.clone();
    let mut t = Timeline::open(root)?;
    t.save_action(root, Action::Undo)?;
    assert!(t.clips.is_empty());
    assert!(stale.save(root).is_err());
    let mut t = Timeline::open(root)?;
    t.save_action(root, Action::Redo)?;
    assert_eq!(t.clips[0].source, root.join("here.osv"));
    assert_eq!(t.revision, 3);
    for i in 0..53 {
        t.clips[0].volume = i as f32;
        t.save(root)?;
    }
    let log = history::inspect(&path, t.revision)?;
    assert_eq!(log.undo.len(), 50);
    let dir = root.join(".rosmo/.timeline.json.history");
    assert_eq!(fs::read_dir(&dir)?.count(), 51);
    let last = dir.join(format!("snapshot-{}.json", t.revision - 1));
    let bytes = fs::read(&last)?;
    fs::write(&last, b"{}")?;
    assert!(t.save_action(root, Action::Undo).is_err());
    assert!(history::diff(&path, t.revision, false).is_err());
    assert_eq!(Timeline::open(root)?.revision, t.revision);
    fs::write(last, bytes)?;
    t.save_action(root, Action::Undo)?;
    assert_eq!(t.clips[0].volume, 51.);
    t.clips[0].volume = 90.;
    t.save(root)?;
    assert!(t.save_action(root, Action::Redo).is_err());
    Ok(())
}
