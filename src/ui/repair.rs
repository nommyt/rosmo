//! The same tools operate on a standalone cut and on an isolated shot.
//! The strip in the inspector counts source frames. The sequence lane
//! projects these ranges into displayed time, including speed curves.
use super::*;
use rosmo::track::{Tool, Track};
pub(super) const AMBER: u32 = 0xffb961;

pub(super) fn arm(s: &mut State, shot: Option<usize>, tool: Tool) {
    if let Some(i) = shot {
        s.studio.arm_subject(i, tool)
    } else {
        s.arm();
        if s.armed {
            s.track_tool = tool;
        }
    }
}

fn seek(s: &mut State, shot: Option<usize>, f: usize) {
    if let Some(i) = shot {
        let st = &mut s.studio;
        let Some(part) = st.doc.clips.get(i) else {
            return;
        };
        let out = st.doc.spans()[i].start + part.local_frame(f, st.doc.fps);
        st.index = i;
        st.seek(out);
    } else {
        s.seek(f)
    }
}
fn follow_edit(s: &mut State, shot: Option<usize>, settings: rosmo::project::Follow) {
    if let Some(index) = shot {
        s.studio
            .change(rosmo::sequence::Change::Follow { index, settings });
    } else {
        let mut e = s.edit.clone();
        if let Err(err) = settings.apply(&mut e, s.frames()) {
            s.status = err.to_string();
            return;
        }
        s.change(|edit| *edit = e);
        s.status.clear();
    }
    s.track_mark = None;
}

pub(super) fn panel(s: &State, shot: Option<usize>, track: &Track) -> El {
    let (start, end, frame, fps) = if let Some(i) = shot {
        let st = &s.studio;
        let c = &st.doc.clips[i];
        let Some((_, frame)) = st.doc.locate(st.frame, i) else {
            return el();
        };
        (c.start, c.end, frame, c.fps)
    } else {
        (s.edit.start, s.edit.end, s.frame, s.fps() as f64)
    };
    let gaps = track.gaps(start, end);
    let count: usize = gaps.iter().map(|g| g[1] - g[0]).sum();
    let seconds = s.repair_quarters as f64 / 4.;
    let radius = ((seconds * fps).round() as usize).max(1);
    let mut pane = col().gap(7.);
    if s.job.is_some() {
        return pane;
    }
    if shot.is_some() && s.studio.selecting {
        return pane
            .child(label(s.studio.track_tool.name(), 13., 600., MINT))
            .child(label("Drag a box over the subject", 12., 450., LIGHT));
    }
    let edit = shot.map_or(&s.edit, |i| s.studio.doc.clips[i].edit.as_ref());
    let number = edit.nearest(frame).unwrap();
    let anchor = track.start;
    let mut nav = row()
        .center_y()
        .gap(5.)
        .child(label(
            format!("Subject {} / {}", number + 1, edit.subject_count()),
            12.,
            600.,
            LIGHT,
        ))
        .child(spacer());
    let jump = move |s: &mut State, target: usize| {
        if let Some(i) = shot {
            s.studio.index = i;
            s.studio.seek(target);
        } else {
            s.seek(target)
        }
    };
    for (n, key, title) in [
        (number.checked_sub(1), "prev-subject", "Prev"),
        (Some(number + 1), "next-subject", "Next"),
    ] {
        let Some(path) = n.and_then(|i| edit.subject(i)) else {
            continue;
        };
        let target = if let Some(i) = shot {
            let st = &s.studio;
            let part = &st.doc.clips[i];
            let Some(r) = part.output_range(path.start..path.end, st.doc.fps) else {
                continue;
            };
            let skip = i.checked_sub(1).map_or(0, |j| st.doc.clips[j].join.frames);
            let from = r.start.max(skip);
            let to = r.end.min(part.len_at(st.doc.fps) - part.join.frames);
            if from >= to {
                continue;
            }
            st.doc.spans()[i].start + from
        } else {
            path.start
        };
        nav = nav.child(btn(key, title, move |s| jump(s, target)));
    }
    pane = pane.child(nav);
    if number > 0 && track.start > start && edit.subject(number - 1).unwrap().end == anchor {
        pane = pane
            .child(label("Transition from previous subject", 12., 500., DIM))
            .child(segment(
                "handoff",
                ["Smooth", "Linear", "Cut", "Manual"],
                track.handoff as u8,
                move |s, v| {
                    follow_edit(
                        s,
                        shot,
                        rosmo::project::Follow {
                            at: Some(anchor),
                            handoff: Some(rosmo::track::Handoff::ALL[v as usize]),
                            ..Default::default()
                        },
                    );
                },
            ));
    }
    if !gaps.is_empty() {
        pane = pane.child(btn(
            "review-gaps",
            "Review tracking gaps",
            markers::queue::open,
        ));
    }
    let x = |f: usize| TRACK * (f.clamp(start, end) - start) as f32 / (end - start) as f32;
    let mark = s
        .track_mark
        .as_ref()
        .filter(|m| {
            m.shot == shot
                && (start..end).contains(&m.frame)
                && track.contains(m.frame)
                && m.path.ptr_eq(&std::sync::Arc::downgrade(&track.samples))
        })
        .map(|m| m.frame);
    let mut bar = el()
        .size(TRACK, 20.)
        .key("repair-strip")
        .radius(4.)
        .fill(c(BG))
        .cursor(Cursor::Pointer);
    for t in edit.subjects().filter(|t| t.start != anchor) {
        let l = x(t.start);
        let r = x(t.end);
        if r > l {
            bar = bar.child(
                el().size(r - l, 10.)
                    .absolute(l, 5.)
                    .radius(3.)
                    .fill(c(0x284364)),
            );
        }
    }
    let l = x(track.start);
    let r = x(track.end);
    if r > l {
        bar = bar.child(
            el().size(r - l, 10.)
                .absolute(l, 5.)
                .radius(3.)
                .fill(c(0x3678bc)),
        );
    }
    for &[a, b] in &gaps {
        bar = bar.child(
            el().size((x(b) - x(a)).max(2.), 10.)
                .absolute(x(a).min(TRACK - 2.), 5.)
                .fill(c(AMBER)),
        );
    }
    if let Some(f) = mark {
        bar = bar.child(
            el().size(3., 20.)
                .absolute(x(f).min(TRACK - 3.), 0.)
                .fill(c(MINT)),
        );
    }
    bar = bar
        .child(
            el().size(2., 20.)
                .absolute(x(frame).min(TRACK - 2.), 0.)
                .fill(c(LIGHT)),
        )
        .on_drag(move |s: &mut State, d: &mut Drag, _| {
            let f = start + ((d.x / d.w).clamp(0., 1.) * (end - start) as f32) as usize;
            seek(s, shot, f.min(end - 1));
        });
    pane = pane.child(bar);
    if count > 0 {
        // A short source gap may disappear completely at higher speeds.
        // Skip those spans and any samples hidden inside a transition.
        let (current, base) = shot.map_or((frame, 0), |i| {
            (s.studio.frame, s.studio.doc.spans()[i].start)
        });
        let jump = move |s: &mut State, f| {
            if let Some(i) = shot {
                s.studio.index = i;
                s.studio.seek(f);
            } else {
                s.seek(f);
            }
        };
        let targets: Vec<_> = gaps
            .iter()
            .filter_map(|&[a, b]| {
                let Some(i) = shot else { return Some(a) };
                let st = &s.studio;
                let part = &st.doc.clips[i];
                let shown = part.output_range(a..b, st.doc.fps)?;
                let skip = i
                    .checked_sub(1)
                    .map_or(0, |prev| st.doc.clips[prev].join.frames);
                let lo = shown.start.max(skip);
                let hi = shown.end.min(part.len_at(st.doc.fps) - part.join.frames);
                (lo < hi).then_some(base + lo)
            })
            .collect();
        let mut row = row()
            .center_y()
            .gap(5.)
            .child(label(
                format!("{:.1} s estimated", count as f64 / fps),
                12.,
                550.,
                AMBER,
            ))
            .child(spacer());
        if let (Some(&first), Some(&last)) = (targets.first(), targets.last()) {
            let prev = targets
                .iter()
                .rev()
                .find(|&&n| n < current)
                .copied()
                .unwrap_or(last);
            let next = targets
                .iter()
                .find(|&&n| n > current)
                .copied()
                .unwrap_or(first);
            row = row
                .child(btn("prev-gap", "Prev", move |s| jump(s, prev)))
                .child(btn(
                    if shot.is_some() {
                        "track-gap"
                    } else {
                        "next-gap"
                    },
                    "Next",
                    move |s| jump(s, next),
                ));
        }
        pane = pane.child(row);
    }
    if !(start..end).contains(&frame) {
        return pane;
    }
    if shot.is_some_and(|i| s.studio.doc.track_seed(i, s.studio.frame).is_err()) {
        return pane.child(label(
            "Seek outside the transition to repair",
            12.,
            450.,
            DIM,
        ));
    }
    let mut ops = row().gap(6.);
    if frame > track.start.max(start) && frame < track.end {
        ops = ops.child(btn("split-subject", "Split here", move |s| {
            follow_edit(
                s,
                shot,
                rosmo::project::Follow {
                    at: Some(anchor),
                    split: Some(frame),
                    ..Default::default()
                },
            )
        }));
    } else if let Some(free) = edit.vacant(frame, start..end)
        && free.len() >= 2
    {
        let tool = Tool::Add(free.start, free.end);
        ops = ops.child(btn("add-subject", "Add subject", move |s| {
            arm(s, shot, tool)
        }));
    }
    if shot.is_some() {
        ops = ops.child(btn("remove-subject", "Remove", move |s| {
            follow_edit(
                s,
                shot,
                rosmo::project::Follow {
                    at: Some(anchor),
                    remove: Some(true),
                    ..Default::default()
                },
            )
        }));
    }
    pane = pane.child(ops);
    if track.estimated(frame) || !track.contains(frame) {
        pane = pane.child(
            btn("join-track", "Reacquire subject", move |s| {
                arm(s, shot, Tool::Recover)
            })
            .w(TRACK),
        );
    }
    if track.contains(frame) {
        let lo = frame.saturating_sub(radius).max(start).max(track.start);
        let hi = (frame + radius + 1).min(end).min(track.end);
        pane = pane
            .child(sequence::step(
                "Repair radius",
                format!("{seconds:.2} s"),
                |s, d| s.repair_quarters = (s.repair_quarters + d).clamp(1, 120),
            ))
            .child(mono(format!("Source frames  {lo} – {}", hi - 1), 11., DIM));
        let mut buttons = row()
            .gap(6.)
            .child(btn("pin-track", "Correct position", move |s| {
                arm(s, shot, Tool::Pin(radius))
            }));
        if hi - lo >= 2 {
            buttons = buttons.child(btn("retrack", "Retrack section", move |s| {
                arm(s, shot, Tool::Retrack(radius))
            }));
        }
        pane = pane.child(buttons);
        if let Some(a) = mark {
            let mut controls = row().gap(6.).center_y();
            if frame.abs_diff(a) > 1 && !track.estimated(frame) {
                controls = controls.child(btn("bridge-to", "Bridge to here", move |s| {
                    let anchors = [a.min(frame), a.max(frame)];
                    if let Some(index) = shot {
                        s.studio.change(rosmo::sequence::Change::Follow {
                            index,
                            settings: rosmo::project::Follow {
                                bridge: Some(anchors),
                                ..Default::default()
                            },
                        });
                    } else {
                        let mut edit = s.edit.clone();
                        let change = rosmo::project::Follow {
                            bridge: Some(anchors),
                            ..Default::default()
                        };
                        if let Err(e) = change.apply(&mut edit, s.frames()) {
                            s.status = e.to_string();
                            return;
                        }
                        s.change(|e| *e = edit);
                        s.status = "Bridged occlusion · Estimated frames in amber".into();
                    }
                    s.track_mark = None;
                }));
            } else {
                controls = controls.child(label("Seek to a visible frame", 12., 500., MINT));
            }
            pane =
                pane.child(controls.child(btn("bridge-clear", "Clear", |s| s.track_mark = None)));
            pane = pane.child(mono(
                format!("Anchor  {a}  ·  Interior is estimated"),
                11.,
                DIM,
            ));
        } else if !track.estimated(frame) {
            let path = std::sync::Arc::downgrade(&track.samples);
            pane = pane.child(
                btn("bridge-from", "Mark before occlusion", move |s| {
                    s.track_mark = Some(crate::state::TrackMark {
                        frame,
                        shot,
                        path: path.clone(),
                    });
                })
                .w(TRACK),
            );
        }
    }
    pane
}

fn search_view(s: &State) -> Option<[f32; 3]> {
    let camera = if s.studio.active {
        let st = &s.studio;
        if !st.selecting {
            return None;
        }
        if st.search.is_some() {
            return st.search;
        }
        let (_, f) = st.doc.locate(st.frame, st.index)?;
        let edit = &st.doc.clips[st.index].edit;
        let mut cam = edit.at(f);
        if st.doc.output.format == 1 && edit.format != 1 {
            cam[3] = edit.portrait_at(f)[3];
        }
        cam
    } else {
        if !s.armed || s.edit.format == 3 {
            return None;
        }
        if s.search.is_some() {
            return s.search;
        }
        s.edit.at(s.frame)
    };
    Some([
        wrap(camera[0]),
        camera[1].clamp(-90., 90.),
        camera[3].clamp(15., 175.),
    ])
}
fn look(s: &mut State, view: Option<[f32; 3]>) {
    if s.studio.active {
        s.studio.look(view);
    } else {
        s.search = view;
        s.refresh();
    }
}
pub(super) fn search_buttons(s: &State) -> El {
    let Some([x, y, fov]) = search_view(s) else {
        return el();
    };
    let active = if s.studio.active {
        s.studio.search
    } else {
        s.search
    };
    let mut bar = row()
        .gap(5.)
        .center_y()
        .child(btn("look-wide", "Look wider", move |s| {
            look(s, Some([x, y, 165.]))
        }))
        .child(btn("look-reset", "Reset view", |s| look(s, None)));
    if active.is_some() {
        bar = bar.child(mono(format!("{fov:.0}°"), 11., MINT));
    }
    col().gap(5.).child(bar).child(label(
        "Right-drag to look around · Scroll to zoom",
        12.,
        450.,
        LIGHT,
    ))
}
pub(super) fn zoom(s: &mut State, delta: f32) {
    if let Some([x, y, fov]) = search_view(s) {
        if delta.is_finite() && delta != 0. {
            look(s, Some([x, y, (fov * (-delta).exp()).clamp(15., 175.)]));
        }
    } else if s.studio.active {
        s.studio.zoom_view(delta)
    } else {
        s.wheel_zoom(delta)
    }
}
pub(super) fn look_drag(s: &mut State, d: &mut Drag, button: rune::PointerButton) -> bool {
    if d.phase == Phase::Down
        && button == rune::PointerButton::Secondary
        && let Some([x, y, fov]) = search_view(s)
    {
        d.data = -3.;
        d.data_rect = [x, y, 0., fov];
        return true;
    }
    if d.data != -3. {
        return false;
    }
    if search_view(s).is_some() && !d.cancelled && !d.escaped {
        let [x, y, _, fov] = d.data_rect;
        look(
            s,
            Some([
                wrap(x - d.dx * fov / d.w),
                (y + d.dy * fov / d.w).clamp(-90., 90.),
                fov,
            ]),
        );
    }
    true
}
