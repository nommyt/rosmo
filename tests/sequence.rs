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
    run(&["still", "8", "mix.png"], None, true);
    let out = run(&["export"], None, true);
    assert_eq!(out["completed"], 37);
    let file = out["output"].as_str().unwrap();
    run(&["export", file], None, false);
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
