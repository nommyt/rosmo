use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn machine_contract() {
    for args in [&["agent", "schema"][..], &["agent", "nonexistent"][..]] {
        let out = Command::new(env!("CARGO_BIN_EXE_rosmo"))
            .args(args)
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        if args[1] == "schema" {
            assert!(out.status.success());
            assert_eq!(v["api"], 1);
            assert_eq!(
                v["timeline"]["camera_effects"].as_array().unwrap().len(),
                10
            );
            assert_eq!(
                v["timeline"]["effect_shapes"],
                json!(["pulse", "enter", "exit", "hold"])
            );
            assert_eq!(
                v["timeline"]["connection_curves"],
                json!([
                    "inherit",
                    "smooth",
                    "linear",
                    "ease_in",
                    "ease_out",
                    "hold",
                    "fast_both",
                    "glide"
                ])
            );
            for (key, required, len) in [
                ("camera_moves", "sky_flip_cw", 12),
                ("transitions", "whip_left", 20),
            ] {
                let catalog = v["timeline"][key].as_array().unwrap();
                assert!(catalog.contains(&json!(required)));
                assert_eq!(catalog.len(), len);
            }
        } else {
            assert!(!out.status.success());
            assert!(v["error"].is_string())
        }
    }
}

fn runner(cwd: &std::path::Path) -> impl Fn(&[&str], Option<Value>, bool) -> Value + '_ {
    move |args: &[&str], body: Option<Value>, ok: bool| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rosmo"))
            .current_dir(cwd)
            .env("XDG_DATA_HOME", cwd.join("data"))
            .arg("agent")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(value) = body {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(value.to_string().as_bytes())
                .unwrap();
        }
        let out = child.wait_with_output().unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.success(), ok, "{args:?} returned {v}");
        v
    }
}

#[test]
#[ignore = "Set ROSMO_TEST_CLIP to the 0055 chairlift recording"]
fn track_lift_repairs() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let run = runner(cwd);
    let clip = fs::canonicalize(std::env::var_os("ROSMO_TEST_CLIP").unwrap()).unwrap();
    let source = clip.to_str().unwrap();
    let doc = "repair.rosmo";
    run(&["init", source, doc], None, true);
    run(
        &["edit", doc, "-"],
        Some(
            json!({"revision":0,"set":{"camera":[-122,0,0,100],"start":0,"end":24,"level":2,"curvature":0.0,"size":0}}),
        ),
        true,
    );
    run(
        &["track", doc, "1", "0", "0.37", "0.29", "0.61", "0.72"],
        None,
        true,
    );
    run(
        &["scout", doc, "10", "-122", "0", "100", "view.png"],
        None,
        true,
    );
    assert!(cwd.join("view.png").is_file());
    for (rev, radius, ok) in [("1", "3", false), ("2", "9000", false), ("2", "3", true)] {
        run(
            &[
                "pin-track",
                doc,
                rev,
                "10",
                radius,
                "0.37",
                "0.29",
                "0.61",
                "0.72",
                "--view",
                "-122",
                "0",
                "100",
            ],
            None,
            ok,
        );
    }
    let before: Value = serde_json::from_slice(&fs::read(cwd.join(doc)).unwrap()).unwrap();
    assert_eq!(before["edit"]["camera"], json!([-122.0, 0.0, 0.0, 100.0]));
    run(
        &["edit", doc, "-"],
        Some(json!({"revision":3,"follow":{"bridge":[4,18]}})),
        true,
    );
    let held = run(&["summary", doc], None, true);
    assert_eq!(held["tracking"]["gaps"], json!([[5, 18]]));
    run(
        &["edit", doc, "-"],
        Some(json!({"revision":4,"follow":{"bridge":[6,18]}})),
        false,
    );
    run(
        &[
            "recover-track",
            doc,
            "4",
            "10",
            "0.37",
            "0.29",
            "0.61",
            "0.72",
            "--view",
            "-122",
            "0",
            "100",
        ],
        None,
        true,
    );
    run(
        &[
            "retrack", doc, "5", "10", "3", "0.37", "0.29", "0.61", "0.72",
        ],
        None,
        true,
    );
    assert!(
        run(&["summary", doc], None, true)["tracking"]["estimated_in_trim"]
            .as_u64()
            .unwrap()
            < 13
    );
    run(
        &["edit", doc, "-"],
        Some(json!({"revision":6,"follow":{"end":10}})),
        true,
    );
    let add = |rev, first, ok| {
        run(
            &[
                "add-track",
                doc,
                rev,
                "15",
                first,
                "24",
                "0.37",
                "0.29",
                "0.61",
                "0.72",
                "--view",
                "-122",
                "0",
                "100",
            ],
            None,
            ok,
        )
    };
    let stale = add("6", "10", false);
    assert_eq!(stale["error"], "Revision mismatch");
    let overlap = add("7", "9", false);
    assert!(overlap["error"].as_str().unwrap().contains("free frames"));
    let paired = add("7", "10", true);
    assert_eq!(paired["subjects"], json!([[0, 10], [10, 24]]));
    run(
        &["edit", doc, "-"],
        Some(json!({"revision":8,"follow":{"at":15,"handoff":"cut","smooth":80}})),
        true,
    );
    run(
        &["edit", doc, "-"],
        Some(json!({"revision":9,"follow":{"at":2,"end":11}})),
        false,
    );
    run(
        &["edit", doc, "-"],
        Some(json!({"revision":9,"set":{"level":3}})),
        true,
    );
    let second = run(&["summary", doc, "15"], None, true);
    assert_eq!(second["tracking"]["handoff"], "cut");
    assert_eq!(second["tracking"]["smooth"], 80.);
    let shot = cwd.join(doc);
    let root = cwd.join("stabilized");
    fs::create_dir(&root).unwrap();
    let root = root.to_str().unwrap();
    run(
        &["folder", root, second["source"].as_str().unwrap()],
        None,
        true,
    );
    run(
        &["timeline", root, "edit", "-"],
        Some(json!({"revision":0,"ops":[
            {"op":"add","project":shot},{"op":"stabilize","index":0,"level":2,"flow":false},
            {"op":"stabilize","index":0,"level":3}
        ]})),
        true,
    );
    let view = run(&["timeline", root, "camera", "15"], None, true);
    assert_eq!(view["level"], 3);
    assert_eq!(view["flow"], false);
    assert_eq!(view["subjects"], second["subjects"]);
    assert_eq!(view["follow"]["handoff"], "cut");
    for (a, b) in view["camera"]
        .as_array()
        .unwrap()
        .iter()
        .zip(second["camera"].as_array().unwrap())
    {
        assert!((a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 0.001);
    }
    run(
        &["edit", doc, "-"],
        Some(json!({"revision":10,"set":{"tracking":null}})),
        true,
    );
    assert_eq!(
        run(&["summary", doc, "15"], None, true)["subjects"],
        json!([])
    );
}

#[test]
#[ignore = "Set ROSMO_TEST_CLIP to a short Osmo recording"]
fn agent_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let run = runner(cwd);
    let clip = fs::canonicalize(std::env::var_os("ROSMO_TEST_CLIP").unwrap()).unwrap();
    run(&["init", clip.to_str().unwrap(), "a.rosmo"], None, true);
    let source = clip.to_str().unwrap();
    run(&["init", source, "ride.rosmo"], None, true);
    run(
        &["edit", "ride.rosmo", "-"],
        Some(json!({"revision":0,"preset":"smooth-pov","set":{"end":4}})),
        true,
    );
    let shot = run(&["summary", "ride.rosmo"], None, true);
    run(&["init", source, "moments.rosmo"], None, true);
    let log = run(
        &["edit", "moments.rosmo", "-"],
        Some(
            json!({"revision":0,"set":{"start":10,"end":30},"marks":[{"frame":15,"label":"Gate"},{"frame":12,"color":"rose"},{"frame":15,"to":23}]}),
        ),
        true,
    );
    assert_eq!(log["marks"][1]["frame"], 23);
    assert_eq!(log["marks"][1]["label"], "Gate");
    run(
        &["edit", "moments.rosmo", "-"],
        Some(json!({"revision":1,"marks":[{"frame":12,"label":"Changed"},{"frame":23,"to":12}]})),
        false,
    );
    assert_eq!(
        run(&["summary", "moments.rosmo"], None, true)["marks"],
        log["marks"]
    );
    let review = run(
        &["review", "moments.rosmo", "flags.png", "marks"],
        None,
        true,
    );
    assert_eq!(review["samples"][0][0], 12);
    assert_eq!(review["samples"][1][0], 23);
    assert_eq!(
        run(&["gaps", "moments.rosmo"], None, true)["gaps"],
        json!([])
    );
    assert_eq!(shot["camera"], json!([0.0, -47.0, 0.0, 170.0]));
    assert_eq!(shot["level"], 3);
    let report = run(&["seams", "ride.rosmo", "1", "2"], None, true);
    assert_eq!(report["frames"].as_array().unwrap().len(), 2);
    assert!(report["mean"]["balanced_mae"].is_number());
    let brief = run(&["seams", "ride.rosmo", "1", "2", "--summary"], None, true);
    assert_eq!(brief["mean"], report["mean"]);
    assert!(brief.get("frames").is_none());
    let rate = run(&["playback", "ride.rosmo", "0", "4"], None, true);
    assert!(rate["steady_fps"].as_f64().unwrap() > 0.);
    run(&["playback", "ride.rosmo", "3", "2"], None, false);
    run(&["init", source, "move.rosmo"], None, true);
    run(
        &["edit", "move.rosmo", "-"],
        Some(json!({"revision":0,"set":{"start":2,"end":32},"camera_move":"tilt_up"})),
        true,
    );
    let moved = run(&["summary", "move.rosmo", "2"], None, true);
    assert_eq!(moved["camera"][1], -90.);
    assert_eq!(moved["keys"], 2);
    run(
        &["edit", "move.rosmo", "-"],
        Some(json!({"revision":1,"camera_move":"tilt_down"})),
        false,
    );
    run(
        &["edit", "move.rosmo", "-"],
        Some(json!({"revision":1,"set":{"effects":[{"kind":"tiny_planet","start":4,"end":29}]}})),
        true,
    );
    let peak = run(&["summary", "move.rosmo", "16"], None, true);
    assert_eq!(peak["keys"], 2);
    assert_eq!(peak["render_curvature"], 1.);
    assert_eq!(peak["effect"]["shape"], "pulse");
    assert!(peak["render_camera"][3].as_f64().unwrap() > 290.);
    run(
        &["edit", "move.rosmo", "-"],
        Some(json!({"revision":2,"set":{"effects":[{"kind":"sky_tunnel","start":4,"end":4}]}})),
        false,
    );
    let original = fs::read(cwd.join("ride.rosmo")).unwrap();
    for bad in [
        &["seams", "ride.rosmo", "3", "2"][..],
        &["seams", "ride.rosmo", "0", "0"][..],
        &["board", "ride.rosmo", "0"][..],
        &["board", "ride.rosmo", "1", "0.33"][..],
        &["apply-cut", ".", "ride.rosmo"][..],
    ] {
        run(bad, None, false);
        assert_eq!(original, fs::read(cwd.join("ride.rosmo")).unwrap());
    }
    fs::create_dir(cwd.join(".rosmo")).unwrap();
    fs::write(cwd.join(".rosmo/links.json"), json!([source]).to_string()).unwrap();
    run(&["apply-cut", ".", "ride.rosmo"], None, true);
    run(&["apply-cut", ".", "ride.rosmo"], None, false);
    run(&["cut", ".", source, "copy.rosmo"], None, true);
    let copy = run(&["summary", "copy.rosmo"], None, true);
    assert_eq!(shot["curvature"], copy["curvature"]);
    assert_eq!(shot["camera"], copy["camera"]);
    let fix = [
        "fix-view",
        "copy.rosmo",
        "0",
        "2",
        "1",
        "0",
        "-13",
        "0",
        "172",
    ];
    run(&fix, None, true);
    run(&fix, None, false);
    run(
        &["save-view", "copy.rosmo", "2", "ride.rosmoview"],
        None,
        true,
    );
    run(
        &["save-view", "copy.rosmo", "2", "ride.rosmoview"],
        None,
        false,
    );
    run(
        &["load-view", "ride.rosmo", "1", "ride.rosmoview"],
        None,
        true,
    );
    let angle = run(&["summary", "ride.rosmo", "3"], None, true);
    assert_eq!(angle["camera"][1], -13.);
    assert_eq!(angle["level"], 3);
    assert_eq!(angle["keys"], 0);
    run(
        &["load-view", "ride.rosmo", "2", "ride.rosmoview", "path"],
        None,
        true,
    );
    assert_eq!(
        run(&["summary", "ride.rosmo", "3"], None, true)["camera"][1],
        -47.
    );
    run(
        &["load-view", "ride.rosmo", "3", "ride.rosmoview", "angle"],
        None,
        false,
    );
    let change = ["edit", "a.rosmo", "-"];
    let patch = json!({"revision":0,"preset":"reels","set":{"start":1,"end":5,"color":{"profile":2,"shoulder":22}}});
    let saved = run(&change, Some(patch.clone()), true);
    assert_eq!(saved["dimensions"], json!([1080, 1920]));
    let before = fs::read(cwd.join("a.rosmo")).unwrap();
    for bad in [
        patch,
        json!({"revision":1,"set":{"color":{"profil":2}}}),
        json!({"revision":1,"set":{"end":0}}),
    ] {
        run(&change, Some(bad), false);
        assert_eq!(fs::read(cwd.join("a.rosmo")).unwrap(), before);
    }
    let tiles = run(&["sheet", "a.rosmo", "sheet.png", "2"], None, true);
    assert_eq!(tiles["sheet"]["frames"], json!([2, 4]));
    run(&["still", "a.rosmo", "2", "still.png"], None, true);
    run(
        &["export", "a.rosmo", "test.mp4", "--background", "job"],
        None,
        true,
    );
    run(
        &change,
        Some(json!({"revision":1,"set":{"format":0}})),
        true,
    );
    for _ in 0..300 {
        let v = run(&["status", "job"], None, true);
        match v["state"].as_str().unwrap() {
            "queued" | "running" => std::thread::sleep(std::time::Duration::from_millis(100)),
            "done" => {
                assert_eq!(v["revision"], 1);
                assert!(cwd.join("test.mp4").is_file());
                let cmd = |a: &[&str]| run(a, None, true);
                assert_eq!(
                    cmd(&["query", "a.rosmo", "/edit/format"])["values"]["/edit/format"],
                    0
                );
                assert_eq!(cmd(&["diff", "a.rosmo"])["changes"][0][0], "/edit/format");
                assert_eq!(cmd(&["history", "a.rosmo"])["undo"][0][0], 1);
                assert_eq!(cmd(&["undo", "a.rosmo", "2"])["revision"], 3);
                let check = cmd(&["verify", "a.rosmo", "test.mp4", "--decode"]);
                assert_eq!(check["ok"], true, "{check}");
                let sheet = cmd(&["review", "a.rosmo", "test.png", "at=4,1,1"]);
                assert_eq!(sheet["samples"][0][0], 1);
                assert_eq!(sheet["samples"][1][0], 4);
                run(&["review", "a.rosmo", "bad.png", "at=0"], None, false);
                assert_eq!(cmd(&["redo", "a.rosmo", "3"])["revision"], 4);
                return;
            }
            _ => panic!("{v}"),
        }
    }
    panic!("job timed out")
}
