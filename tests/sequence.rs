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
        curve: vec![],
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
        {"op":"mark","mark":{"frame":3,"label":"Beat"}},
        {"op":"mark","index":1,"mark":{"frame":1,"label":"Cut","color":"mint"}},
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
    let marks = run(&["review", "marks.png", "marks"], None, true);
    assert_eq!(marks["samples"][0][0], 3);
    assert_eq!(marks["samples"][1][0], report["markers"][1]["output"]);
    assert_eq!(run(&["gaps"], None, true)["gaps"], json!([]));
    run(&["review", "gaps.png", "gaps"], None, false);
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
    let cue = json!({"op":"caption","cue":{"start":7,"end":11,"text":"SNOW","style":{"look":"yellow","size":12,"y":50}}});
    let add = |rev| Some(json!({"revision":rev,"ops":[cue]}));
    assert_eq!(run(&["edit", "-"], add(5), true)["revision"], 6);
    run(&["edit", "-"], add(6), false);
    assert_eq!(run(&["camera", "9"], None, true)["caption"]["text"], "SNOW");
    assert_eq!(run(&["srt", "sub.srt"], None, true)["revision"], 6);
    run(&["srt", "sub.srt"], None, false);
    run(&["review", "sub.png", "captions"], None, true);
    assert!(root.join("sub.png").is_file());
    let copied = run(&["keyframes", "0", "0", "11"], None, true);
    assert_eq!(copied["block"]["fps"], 24.);
    let paste = json!({"op":"key_range","index":1,"action":{"kind":"paste","block":copied["block"],"to":5}});
    let report = run(&edit, Some(json!({"revision":6,"ops":[paste]})), true);
    assert_eq!(report["revision"], 7);
    let moved = run(&["keyframes", "1", "5", "19"], None, true);
    assert_eq!(moved["block"]["fps"], 30.);
    let reverse =
        json!({"op":"key_range","index":1,"action":{"kind":"reverse","first":5,"last":19}});
    run(
        &edit,
        Some(json!({"revision":7,"ops":[reverse,paste]})),
        false,
    );
    assert_eq!(run(&["keyframes", "1", "5", "19"], None, true), moved);
    assert_eq!(run(&["undo", "7"], None, true)["revision"], 8);
    run(&["keyframes", "1", "5", "19"], None, false);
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
    let check = |name: &str, frames: usize, windows: [usize; 2]| {
        let result = cli(&["export", name]);
        assert!(result.status.success(), "{result:?}");
        let audio = rosmo::media::tool("ffmpeg")
            .current_dir(root)
            .args([
                "-v", "error", "-i", name, "-ar", "48000", "-ac", "1", "-f", "s16le", "-",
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

        assert!(samples.len().abs_diff(frames * 4000) < 1024);
        for start in windows {
            let n = samples[start..start + 12000]
                .windows(2)
                .filter(|v| v[0] < 0 && v[1] >= 0)
                .count();
            assert!(n.abs_diff(110) < 4, "{} Hz", n * 4);
        }
    };
    check("retime.mp4", 30, [24000, 100800]);
    let ramps = json!({"revision":1,"ops":[
        {"op":"speed_ramp","index":0,"points":[[0,1],[6,0.5],[12,1]]},
        {"op":"speed_ramp","index":1,"points":[[12,1],[18,5],[24,1]]}
    ]});
    fs::write(root.join("ramps.json"), ramps.to_string()).unwrap();
    let result = cli(&["edit", "ramps.json"]);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["frames"], 20, "{report}");
    assert!(report["clips"][1]["speed"].is_null());
    assert_eq!(report["clips"][1]["curve"][1][1], 5.);
    check("curve.mp4", 20, [24000, 65500]);
    // Append detached ramps in reverse order. The second ramp starts at
    // a non-zero knot. An overlapping muted layer must not enter the mix.
    let layers = json!({"revision":2,"ops":[
        {"op":"detach_audio","index":1},{"op":"detach_audio","index":0},
        {"op":"add_audio","path":"tone.mp4","settings":{"volume":100,"muted":true}}
    ]});
    fs::write(root.join("layers.json"), layers.to_string()).unwrap();
    let result = cli(&["edit", "layers.json"]);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["audio_layers"].as_array().unwrap().len(), 3);
    check("detached.mp4", 20, [24000, 65500]);
    let pcm = |name: &str| {
        rosmo::media::tool("ffmpeg")
            .current_dir(root)
            .args(["-v", "error", "-i", name, "-f", "s16le", "-"])
            .output()
            .unwrap()
            .stdout
    };
    assert!(pcm("curve.mp4") == pcm("detached.mp4"));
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

#[test]
fn camera_move_catalog_is_editable_and_crosses_longitude() {
    for (_, kind) in CameraMove::GRID.into_iter().flatten() {
        let mut t = Timeline::default();
        let mut c = segment(30., 200);
        c.start = 30;
        c.end = 151;
        std::sync::Arc::make_mut(&mut c.edit).camera = [179., -30., 5., 110.];
        t.insert(0, c).unwrap();
        let op = json!({"op":"camera_move","index":0,"kind":kind});
        t.change(serde_json::from_value(op.clone()).unwrap())
            .unwrap();
        let e = &t.clips[0].edit;
        assert_eq!(e.keys.first().unwrap().0, 30);
        assert_eq!(e.keys.last().unwrap().0, 150);
        let (a, m, b) = (e.at(30), e.at(90), e.at(150));
        let yaw: f32 = (30..150)
            .map(|i| rosmo::edit::wrap(e.at(i + 1)[0] - e.at(i)[0]))
            .sum();
        match kind {
            CameraMove::OrbitCw => assert!((yaw - 360.).abs() < 0.01),
            CameraMove::OrbitCcw => assert!((yaw + 360.).abs() < 0.01),
            CameraMove::SkyFlipCw | CameraMove::SkyFlipCcw => {
                assert!((m[1] - 90.).abs() < 0.001);
                assert!((yaw.abs() - 180.).abs() < 0.01);
                assert_eq!(b[2] - a[2], yaw.signum() * 360.);
            }
            CameraMove::TiltUp => assert_eq!([a[1], b[1]], [-90., 0.]),
            CameraMove::TiltDown => assert_eq!([a[1], b[1]], [0., -90.]),
            CameraMove::RollCw => assert_eq!(b[2] - a[2], 360.),
            CameraMove::RollCcw => assert_eq!(b[2] - a[2], -360.),
            CameraMove::PanRight | CameraMove::PanLeft => assert!((yaw.abs() - 60.).abs() < 0.01),
            CameraMove::PushIn => assert!(a[3] > b[3]),
            CameraMove::PullOut => assert!(a[3] < b[3]),
        }
        assert!(t.change(serde_json::from_value(op).unwrap()).is_err());
    }
}
#[test]
fn follow_trim_and_axes_are_isolated_in_retimed_shots() {
    use rosmo::track::{FollowMode, Track};
    let mut t = Timeline::default();
    let mut c = segment(30., 100);
    c.start = 20;
    c.end = 80;
    let mut samples = vec![[35., 26., 1., 1.]; 100];
    for i in [22, 31, 32, 44, 69] {
        samples[i][3] = 0.;
    }
    let e = std::sync::Arc::make_mut(&mut c.edit);
    e.camera = [3., 7., 0., 92.];
    e.tracking = Some(Track::world(0, samples, 30.));
    let original = c.edit.clone();
    t.insert(0, c).unwrap();
    let set = |settings: Value| {
        serde_json::from_value(json!({"op":"follow","index":0,"settings":settings})).unwrap()
    };
    t.change(set(
        json!({"mode":"pan","start":30,"end":67,"ease_seconds":0.0,"smooth":0}),
    ))
    .unwrap();
    let e = &t.clips[0].edit;
    let track = e.tracking.as_ref().unwrap();
    assert_eq!(track.gaps(20, 80), [[31, 33], [44, 45]]);
    assert_eq!(track.gaps(32, 44), [[32, 33]]);
    assert_eq!(track.mode, FollowMode::Pan);
    assert_eq!(original.tracking.as_ref().unwrap().mode, FollowMode::Both);
    assert_eq!(e.at(29), e.camera);
    assert_eq!(e.at(30), [35., 7., 0., 92.]);
    assert_eq!(e.at(67), e.camera);
    assert!(t.change(set(json!({"mode":"both","end":30}))).is_err());
    assert!(t.change(set(json!({"ease_seconds":6}))).is_err());
    assert_eq!(t.clips[0].edit.at(30)[1], 7.);
    t.change(set(json!({"mode":"tilt"}))).unwrap();
    assert_eq!(t.clips[0].edit.at(30), [3., 26., 0., 92.]);
    for speed in [0.25, 1., 1.5, 3., 8.] {
        let c = &mut t.clips[0];
        c.speed = speed;
        let range = c.follow_range(24.).unwrap();
        for i in 0..c.len_at(24.) {
            assert_eq!(
                range.contains(&i),
                c.edit.tracking_at(c.source_frame(i, 24.))
            );
        }
    }
}

#[test]
fn tracking_seeds_match_output_and_reject_blends() {
    let mut t = Timeline::default();
    let mut a = segment(30., 180);
    a.start = 30;
    a.speed = 2.;
    let mut b = segment(60., 180);
    b.start = 20;
    t.insert(0, a).unwrap();
    t.insert(1, b).unwrap();
    t.change(Change::Transition {
        index: 0,
        kind: Kind::Iris,
        frames: 10,
    })
    .unwrap();
    for (i, span) in t.spans().into_iter().enumerate() {
        for frame in span.start..span.end {
            let source = t.clips[i].source_frame(frame - span.start, t.fps);
            let solo = t.locate(frame, 0) == t.locate(frame, 1);
            assert_eq!(t.track_seed(i, frame).ok(), solo.then_some(source));
        }
    }
    t.output.format = 3;
    assert!(t.track_seed(0, 0).is_err());
    assert!(t.track_seed(2, 0).is_err());
}

#[test]
fn stabilization_changes_only_the_selected_osv_shot() -> anyhow::Result<()> {
    let mut t = Timeline::default();
    let mut a = segment(30., 60);
    a.source = "Ride.OSV".into();
    std::sync::Arc::make_mut(&mut a.edit).set_camera(32, [14., -30., 0., 116.], true);
    t.insert(0, a)?;
    t.change(Change::Split {
        index: 0,
        frame: 26,
    })?;
    let original = t.clips[0].edit.clone();
    let change = |i, level, flow| Change::Stabilize {
        index: i,
        level,
        flow,
    };
    t.change(change(1, Some(3), None))?;
    assert!(t.clips[1].edit.flow);
    t.change(change(1, None, Some(false)))?;
    assert_eq!(t.clips[1].edit.level, 3);
    assert!(!t.clips[1].edit.flow);
    assert_eq!(t.clips[1].edit.keys, original.keys);
    assert_eq!(t.clips[0].edit, original);
    assert_eq!(t.total(), 60);
    assert!(t.change(change(1, Some(4), Some(true))).is_err());
    assert!(!t.clips[1].edit.flow);
    assert!(t.change(change(1, None, None)).is_err());
    assert!(t.change(change(2, Some(1), None)).is_err());
    t.clips[1].source = "flat.MOV".into();
    assert!(t.change(change(1, Some(1), Some(true))).is_err());
    Ok(())
}

#[test]
fn turn_banking_is_independent_per_shot_and_preserves_camera_keys() {
    let mut t = Timeline::default();
    t.insert(0, segment(30., 120)).unwrap();
    t.change(Change::CameraMove {
        index: 0,
        kind: CameraMove::PanRight,
    })
    .unwrap();
    let original = t.clips[0].edit.clone();
    let bank = |index: usize, strength: f32| {
        serde_json::from_value(json!({"op":"bank","index":index,"strength":strength})).unwrap()
    };
    t.change(bank(0, 45.)).unwrap();
    t.change(Change::Split {
        index: 0,
        frame: 60,
    })
    .unwrap();
    let rig = rosmo::djmd::Rig::single(2.);
    assert_ne!(t.clips[0].edit.framed(&rig, 59)[2], 0.);
    assert_eq!(t.clips[1].edit.bank, 45.);
    t.change(bank(1, 0.)).unwrap();
    assert_eq!(t.clips[1].edit.framed(&rig, 60), original.at(60));
    assert_eq!(t.clips[0].edit.bank, 45.);
    assert_eq!(t.clips[0].edit.keys, original.keys);
    assert!(t.change(bank(0, 101.)).is_err());
    assert!(t.change(bank(2, 50.)).is_err());
    assert_eq!(t.clips[0].edit.bank, 45.);
}

fn ramp(index: usize, points: &[(usize, f64)]) -> Change {
    Change::SpeedRamp {
        index,
        preset: None,
        points: Some(points.to_vec()),
    }
}

#[test]
fn speed_curve_preserves_split_samples_and_tracking_at_mixed_rates() {
    for fps in [23.976, 30., 60., 120.] {
        for (_, preset) in Ramp::GRID.into_iter().flatten() {
            let mut t = Timeline::default();
            t.insert(0, segment(30., 90)).unwrap();
            let mut part = segment(fps, 400);
            part.start = 21;
            part.end = 381;
            let e = std::sync::Arc::make_mut(&mut part.edit);
            e.tracking = Some(rosmo::track::Track::world(
                72,
                vec![[1., 0., 1., 1.]; 181],
                fps as f32,
            ));
            t.insert(1, part).unwrap();
            t.change(Change::SpeedRamp {
                index: 1,
                preset: Some(preset),
                points: None,
            })
            .unwrap();
            let part = &t.clips[1];
            let range = part.follow_range(t.fps).unwrap();
            let samples = (0..part.len_at(t.fps))
                .map(|i| {
                    let f = part.source_frame(i, t.fps);
                    assert_eq!(range.contains(&i), part.edit.tracking_at(f));
                    assert_eq!(part.source_frame(part.local_frame(f, t.fps), t.fps), f);
                    if i > 0 {
                        assert_eq!(
                            t.repeated_sample(90 + i - 1, 90 + i),
                            f == part.source_frame(i - 1, t.fps)
                        );
                    }
                    f
                })
                .collect::<Vec<_>>();
            assert!(samples.windows(2).all(|w| w[0] <= w[1]));
            for frame in [67, 128, 215, 327] {
                let mut copy = t.clone();
                copy.change(Change::Split { index: 1, frame }).unwrap();
                assert_eq!(copy.total(), t.total());
                assert_eq!(copy.clips[1].curve, copy.clips[2].curve);
                for (i, &source) in samples.iter().enumerate() {
                    assert_eq!(copy.locate(i + 90, 1).unwrap().1, source);
                }
            }
        }
    }
}

#[test]
fn custom_curve_has_exact_duration_and_rejects_bad_edits() {
    let mut t = Timeline::default();
    t.insert(0, segment(30., 240)).unwrap();
    t.change(ramp(0, &[(0, 1.), (120, 3.), (240, 1.)])).unwrap();
    let c = &t.clips[0];
    assert_eq!(t.total(), 120);
    assert_eq!(c.shift_boundary(0, 1.), 45);
    assert_eq!(c.shift_boundary(120, -1.), 45);
    assert!((c.speed_at(45.) - 2.).abs() < 1e-7);
    assert_eq!(c.local_frame(120, 30.), 60);
    let before = c.curve.clone();
    for wrong in [
        vec![],
        vec![(0, 1.)],
        vec![(0, 1.), (0, 2.)],
        vec![(2, 1.), (1, 2.)],
        vec![(0, 1.), (241, 2.)],
        vec![(0, 1.), (240, 8.01)],
        vec![(0, f64::NAN), (1, 2.)],
        vec![(0, 0.), (1, 1.)],
        (0..33).map(|i| (i, 1.)).collect(),
    ] {
        assert!(t.change(ramp(0, &wrong)).is_err());
        assert_eq!(t.clips[0].curve, before);
    }
    t.insert(1, segment(30., 150)).unwrap();
    t.change(Change::Transition {
        index: 0,
        kind: Kind::Iris,
        frames: 35,
    })
    .unwrap();
    assert!(t.change(ramp(0, &[(0, 8.), (240, 8.)])).is_err());
    assert_eq!(t.clips[0].curve, before);
    t.change(Change::Speed {
        index: 0,
        speed: 2.,
    })
    .unwrap();
    assert!(t.clips[0].curve.is_empty());
    assert_eq!(t.total(), 235);
}

#[test]
fn timed_effect_is_source_locked_across_retiming_tracking_and_splits() {
    use rosmo::effects::{Effect, Kind as FxKind, Shape};
    let mut t = Timeline::default();
    let mut p = segment(30., 240);
    let edit = std::sync::Arc::make_mut(&mut p.edit);
    edit.tracking = Some(rosmo::track::Track::world(
        0,
        vec![[21., -5., 1., 1.]; 240],
        30.,
    ));
    edit.keys.push((111, [0., -16., 5., 83.]));
    let original = edit.clone();
    t.insert(0, p).unwrap();
    let fx = Effect {
        kind: FxKind::PlanetTwist,
        start: 58,
        end: 171,
        shape: Shape::Pulse,
        strength: 95.,
    };
    let add = |v| Change::CameraEffect {
        index: 0,
        replace: None,
        effect: Some(v),
    };
    t.change(add(fx)).unwrap();
    assert!(
        t.change(add(Effect {
            start: 100,
            end: 201,
            ..fx
        }))
        .is_err()
    );
    assert_eq!(t.clips[0].edit.effects, [fx]);
    t.change(ramp(0, &[(0, 3.), (130, 0.5), (240, 1.)]))
        .unwrap();
    let unsplit = t.clone();
    t.change(Change::Split {
        index: 0,
        frame: 111,
    })
    .unwrap();
    let rig = rosmo::djmd::Rig::single(2.);
    for frame in 0..t.total() {
        let (i, f) = t.locate(frame, 0).unwrap();
        let shot = &t.clips[i];
        assert_eq!(
            shot.edit.framed(&rig, f),
            unsplit.clips[0].edit.framed(&rig, f)
        );
        let range = shot.output_range(58..171, t.fps).unwrap();
        assert_eq!(
            range.contains(&(frame - t.spans()[i].start)),
            fx.contains(f)
        );
    }
    t.change(Change::CameraEffect {
        index: 0,
        replace: Some(58),
        effect: None,
    })
    .unwrap();
    assert_eq!(*t.clips[0].edit, original);
    assert_eq!(t.clips[1].edit.effects, [fx]);
}

#[test]
fn manual_gap_keys_stay_between_subjects_at_nonuniform_speed() {
    use rosmo::track::Track;
    let mut c = segment(30., 120);
    let e = std::sync::Arc::make_mut(&mut c.edit);
    e.tracking = Some(Track::world(0, vec![[27., 0., 1., 1.]; 30], 30.));
    e.more_tracks
        .push(Track::world(55, vec![[-60., 0., 1., 1.]; 65], 30.));
    let original = c.edit.clone();
    let mut t = Timeline::default();
    t.insert(0, c).unwrap();
    let op = |value| serde_json::from_value::<Change>(value).unwrap();
    t.change(op(
        json!({"op":"speed_ramp","index":0,"points":[[0,0.5],[55,2.0],[120,1.0]]}),
    ))
    .unwrap();
    t.change(op(
        json!({"op":"keyframe","index":0,"frame":40,"camera":[13,10,0,90]}),
    ))
    .unwrap();
    assert!(
        t.change(op(
            json!({"op":"move_keyframe","index":0,"frame":40,"to":55})
        ))
        .is_err()
    );
    t.change(op(
        json!({"op":"follow","index":0,"settings":{"at":60,"mode":"tilt"}}),
    ))
    .unwrap();
    let c = &t.clips[0];
    assert_eq!(c.edit.at(40)[0], 13.);
    assert!(original.keys.is_empty());
    assert_eq!(original.at(90)[0], -60.);
    assert_eq!(c.edit.at(90)[0], 13.);
    for tr in c.edit.subjects() {
        let shown = c.output_range(tr.start..tr.end, t.fps).unwrap();
        for i in 0..t.total() {
            assert_eq!(shown.contains(&i), tr.contains(c.source_frame(i, t.fps)));
        }
    }
}

#[test]
fn camera_connections_survive_split_retiming_and_duplicate_edits() {
    use rosmo::edit::Curve;
    let mut doc = Timeline::default();
    doc.insert(0, segment(30., 120)).unwrap();
    for frame in [10, 90] {
        doc.change(Change::Keyframe {
            index: 0,
            frame,
            camera: Some([frame as f32, 0., 0., 100.]),
            radius: None,
        })
        .unwrap();
    }
    doc.change(Change::Connection {
        index: 0,
        frame: 10,
        curve: Curve::EaseIn,
    })
    .unwrap();
    doc.change(Change::Duplicate { index: 0 }).unwrap();
    doc.change(Change::Connection {
        index: 1,
        frame: 10,
        curve: Curve::Hold,
    })
    .unwrap();
    doc.change(Change::MoveKeyframe {
        index: 1,
        frame: 10,
        to: 12,
    })
    .unwrap();
    assert_eq!(doc.clips[1].edit.curve_from(12), Curve::Hold);
    assert_eq!(doc.clips[0].edit.at(50)[0], 30.);
    doc.change(Change::Split {
        index: 0,
        frame: 45,
    })
    .unwrap();
    doc.change(Change::Speed {
        index: 1,
        speed: 0.5,
    })
    .unwrap();
    let doc: Timeline = serde_json::from_value(serde_json::to_value(doc).unwrap()).unwrap();
    doc.validate().unwrap();
    let f = doc.spans()[1].start + doc.clips[1].local_frame(50, doc.fps);
    let (i, source) = doc.locate(f, 1).unwrap();
    assert_eq!((i, source), (1, 50));
    assert_eq!(doc.clips[i].edit.at(source)[0], 30.);
    assert_eq!(doc.clips[2].edit.at(source)[0], 10.);
}

#[test]
fn detached_layers_survive_picture_changes_and_restore_legacy_music() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let mut t = Timeline::default();
    for (i, fps) in [30., 24., 60.].into_iter().enumerate() {
        let mut c = segment(fps, 240);
        c.source = root.path().join(format!("{i}.osv"));
        t.insert(i, c)?;
    }
    let before = serde_json::to_value(&t)?;
    assert!(before.get("more_music").is_none());
    t = serde_json::from_value(before)?;
    let change = |t: &mut Timeline, v: Value| t.change(serde_json::from_value(v)?);
    change(&mut t, json!({"op":"trim","index":1,"start":48,"end":192}))?;
    change(&mut t, json!({"op":"speed","index":1,"speed":2.0}))?;
    for (index, frames) in [(0, 6), (1, 15)] {
        change(
            &mut t,
            json!({"op":"transition","index":index,"frames":frames,"kind":"dissolve"}),
        )?;
    }
    change(&mut t, json!({"op":"detach_audio","index":1}))?;
    let m = t.layer(0).unwrap();
    assert_eq!(
        (m.start, m.offset, m.duration, m.fade_in, m.fade_out),
        (7.8, 1., 3., 0.2, 0.5)
    );
    assert_eq!(t.clips[1].volume, 0.);
    assert!(t.change(Change::DetachAudio { index: 1 }).is_err());
    let snapshot = serde_json::to_value(&t.music)?;
    t.change(Change::Speed {
        index: 1,
        speed: 1.,
    })?;
    t.change(Change::Remove { index: 1 })?;
    assert_eq!(snapshot, serde_json::to_value(&t.music)?);
    change(
        &mut t,
        json!({"op":"audio","lane":0,"settings":{"muted":true,"start":0.,"volume":42.}}),
    )?;
    assert!(!t.layer(0).unwrap().audible(0., 1.));
    assert!(t.change(Change::SplitAudio { lane: 0, frame: 1 }).is_err());
    t.change(Change::SplitAudio { lane: 0, frame: 30 })?;
    let right = t.layer(1).unwrap();
    assert_eq!(
        (
            right.start,
            right.offset,
            right.duration,
            right.volume,
            right.fade_out
        ),
        (1., 2., 2., 42., 0.5)
    );
    assert!(right.muted);
    assert_eq!(t.layer(0).unwrap().fade_out, 0.);
    t.save(root.path())?;
    let stored: Value = serde_json::from_slice(&fs::read(Timeline::path(root.path()))?)?;
    assert_eq!(stored["more_music"][0]["path"], "1.osv");
    t = Timeline::open(root.path())?;
    assert_eq!(t.layer(1).unwrap().path, root.path().join("1.osv"));
    let snapshot = serde_json::to_value(&t)?;
    assert!(
        change(
            &mut t,
            json!({"op":"audio","lane":1,"settings":{"duration":20.}})
        )
        .is_err()
    );
    assert_eq!(snapshot, serde_json::to_value(&t)?);
    t.change(Change::ClearMusic)?;
    assert!(t.layer(1).is_none());
    assert_eq!(t.layer(0).unwrap().offset, 2.);
    t.change(Change::RemoveAudio { lane: 0 })?;
    assert_eq!(t.audio_layers().count(), 0);
    Ok(())
}

#[test]
fn shot_markers_follow_the_visible_source_clock_and_cuts() -> anyhow::Result<()> {
    use rosmo::markers::{Color, Mark};
    let mut t = Timeline::default();
    t.insert(0, segment(30., 100))?;
    t.insert(1, segment(60., 300))?;
    t.change(Change::Trim {
        index: 1,
        start: Some(12),
        end: Some(240),
    })?;
    t.change(Change::Transition {
        index: 0,
        frames: 10,
        kind: Kind::Dissolve,
    })?;
    let change = |index, frame| Change::Mark {
        index,
        mark: Mark {
            frame,
            label: Some("Turn".into()),
            color: Some(Color::Blue),
            ..Default::default()
        },
    };
    t.change(change(None, 90))?;
    t.change(change(Some(1), 12))?;
    t.change(change(Some(1), 123))?;
    assert_eq!(
        t.markers().iter().map(|p| p.output).collect::<Vec<_>>(),
        [90, 90, 146]
    );
    t.change(serde_json::from_value(
        json!({"op":"speed_ramp","index":1,"points":[[12,0.5],[45,2.0],[240,0.75]]}),
    )?)?;
    let marked = t.markers()[2].output;
    assert_eq!(marked, 90 + t.clips[1].local_frame(123, 30.));
    let total = t.total();
    t.change(Change::Split {
        index: 1,
        frame: 123,
    })?;
    assert_eq!(t.total(), total);
    assert_eq!(t.markers().len(), 3);
    assert_eq!(t.markers()[2].index, Some(2));
    assert_eq!(t.markers()[2].marker.frame, 123);
    t.change(Change::Duplicate { index: 2 })?;
    t.change(Change::Mark {
        index: Some(2),
        mark: Mark {
            frame: 123,
            to: Some(168),
            ..Default::default()
        },
    })?;
    assert_eq!(t.clips[3].visible_marks()[0].frame, 123);
    assert_eq!(t.clips[2].visible_marks()[0].color, Color::Blue);
    assert_eq!(t.clips[2].visible_marks()[0].label, "Turn");
    t.change(Change::Move { index: 2, to: 0 })?;
    assert_eq!(t.markers()[0].index, Some(0));
    assert_eq!(t.marks[0].frame, 90);
    Ok(())
}

#[test]
fn highlight_cuts_merge_ranges_preserve_automation_and_reject_broken_joins() -> anyhow::Result<()> {
    use rosmo::markers::{Color, Mark};
    let mut t = Timeline::default();
    let mut source = segment(30., 210);
    source.start = 20;
    source.end = 200;
    let e = std::sync::Arc::make_mut(&mut source.edit);
    e.set_camera(110, [4., 8., 0., 95.], true);
    for frame in [5, 20, 35, 66, 100, 190, 201] {
        Mark {
            frame,
            color: Some(if frame == 100 {
                Color::Rose
            } else {
                Color::Blue
            }),
            ..Default::default()
        }
        .apply(&mut e.marks, 0..210)?;
    }
    assert_eq!(
        source.highlights(10, 20, Some(Color::Blue)),
        [20..87, 180..200]
    );
    t.insert(0, source)?;
    t.insert(1, segment(30., 60))?;
    t.change(Change::Transition {
        index: 0,
        frames: 15,
        kind: Kind::Dissolve,
    })?;
    let snapshot = serde_json::to_value(&t)?;
    let extract = |color, before| Change::Highlights {
        index: 0,
        before,
        after: 20,
        color: Some(color),
    };
    assert!(t.change(extract(Color::Mint, 10)).is_err());
    assert!(t.change(extract(Color::Blue, 1)).is_err());
    assert_eq!(snapshot, serde_json::to_value(&t)?);
    t.change(extract(Color::Blue, 10))?;
    assert_eq!(t.clips.len(), 3);
    assert_eq!(t.clips[0].join.frames, 0);
    assert_eq!(t.clips[1].join.frames, 15);
    assert_eq!(t.clips[0].edit.at(110), [4., 8., 0., 95.]);
    assert_eq!(t.clips[1].visible_marks()[0].frame, 190);
    assert!(std::sync::Arc::ptr_eq(&t.clips[0].edit, &t.clips[1].edit));
    Ok(())
}

#[test]
fn tracking_queue_skips_invisible_estimates_and_maps_repeated_frames() -> anyhow::Result<()> {
    let mut t = Timeline::default();
    t.insert(0, segment(30., 30))?;
    let mut c = segment(30., 60);
    let mut samples = vec![[0., 0., 1., 1.]; 60];
    for f in [3, 12, 13, 14, 18, 41, 42, 43, 44, 45, 46, 47, 48, 49] {
        samples[f][3] = 0.;
    }
    std::sync::Arc::make_mut(&mut c.edit).tracking =
        Some(rosmo::track::Track::world(0, samples, 30.));
    c.start = 10;
    c.end = 46;
    t.insert(1, c)?;
    t.change(Change::Transition {
        index: 0,
        kind: Kind::Dissolve,
        frames: 3,
    })?;
    for speed in [0.25, 1., 4.] {
        t.change(Change::Speed { index: 1, speed })?;
        let gaps = t.tracking_gaps();
        let mut covered = Vec::new();
        for g in &gaps {
            assert_eq!(g.index, Some(1));
            assert_eq!(g.subject, 0);
            assert_eq!(t.locate(g.frame, 1), Some((1, g.seed)));
            assert!((g.source[0]..g.source[1]).contains(&g.seed));
            covered.extend(g.range[0]..g.range[1]);
        }
        let expected: Vec<_> = (27..t.total())
            .filter(|&f| {
                t.clips[1]
                    .edit
                    .tracking
                    .as_ref()
                    .unwrap()
                    .estimated(t.locate(f, 1).unwrap().1)
            })
            .collect();
        assert_eq!(covered, expected);
    }
    Ok(())
}

#[test]
fn subtitles_follow_output_time_across_cuts_and_repeated_samples() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut t = Timeline::default();
    let mut slow = segment(30., 12);
    slow.speed = 0.25;
    t.insert(0, slow)?;
    let op = |v: Value| serde_json::from_value::<Change>(v).unwrap();
    let input = dir.path().join("input.srt");
    fs::write(
        &input,
        "1\n00:00:00,033 --> 00:00:00,600\nSnow\nDay\n\n2\n00:00:00,600 --> 00:00:01,000\nFinish\n",
    )?;
    let import = op(json!({"op":"import_srt","path":input}));
    t.change(import.clone())?;
    assert!(!t.repeated_sample(0, 1));
    assert!(t.repeated_sample(1, 2));
    assert!(t.caption(0).is_none());
    assert_eq!(t.caption(1).unwrap().text, "Snow\nDay");
    assert_eq!(t.caption(18).unwrap().text, "Finish");
    let original = t.captions.clone();
    assert!(t.change(import).is_err());
    assert!(
        t.change(op(
            json!({"op":"caption","from":1,"cue":{"start":3,"end":20,"text":"Conflicting"}})
        ))
        .is_err()
    );
    assert!(
        t.change(op(
            json!({"op":"caption","from":4,"cue":{"start":3,"end":9,"text":"Missing"}})
        ))
        .is_err()
    );
    assert_eq!(t.captions, original);
    t.change(Change::Split { index: 0, frame: 6 })?;
    t.change(Change::Move { index: 0, to: 1 })?;
    assert_eq!(t.captions, original);
    let output = dir.path().join("export.srt");
    t.output.format = 3;
    assert_eq!(t.write_srt(&output)?, 2);
    assert!(t.write_srt(&output).is_err());
    t.output.format = 0;
    t.change(op(json!({"op":"split_caption","start":1,"frame":7})))?;
    assert_eq!(t.captions.len(), 3);
    t.change(op(json!({"op":"caption","from":7,"cue":{"start":8,"end":17,"text":"Fresh","style":{"look":"title"}}})))?;
    t.change(op(json!({"op":"remove_caption","start":1})))?;
    assert_eq!(t.caption(8).unwrap().text, "Fresh");
    t.change(op(
        json!({"op":"caption_style","style":{"look":"mono","y":30}}),
    ))?;
    assert!(t.captions.iter().all(|c| c.style.y == 30));
    t.change(op(json!({"op":"import_srt","path":output,"replace":true})))?;
    assert_eq!(t.captions, original);
    t.change(op(json!({"op":"caption_visibility","visible":false})))?;
    assert!(t.repeated_sample(0, 1));
    t.save(dir.path())?;
    let reopened = Timeline::open(dir.path())?;
    assert!(reopened.hide_captions);
    assert_eq!(reopened.captions, original);
    Ok(())
}
