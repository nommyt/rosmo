use super::*;
mod speed;
use rosmo::{
    project::Follow,
    sequence::{Change, Kind},
};
pub fn height(s: &State) -> f32 {
    246. + fx::extra(s)
}
fn short(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    if stem.starts_with("CAM_")
        && let Some(n) = stem.split('_').nth(2)
    {
        return format!("CAM {n}");
    }
    abbreviated(&stem, 18)
}
pub fn library_drag(s: &mut State, d: &mut Drag, i: usize, w: f32, h: f32) {
    if d.cancelled || d.escaped {
        s.studio.ghost = None;
        return;
    }
    let [x, y] = d.window;
    let moved = d.dx.abs() + d.dy.abs() > 5.;
    let drop = moved && y >= h - height(s) && y <= h && x >= 0. && x <= w;
    if d.phase == Phase::Up {
        s.studio.ghost = None;
        if drop {
            let st = &s.studio;
            let f = st.left + (((x - 20.) / (w - 40.)).clamp(0., 1.) * st.span() as f32) as usize;
            let index = if st.active {
                st.doc
                    .spans()
                    .partition_point(|p| (p.start + p.end) / 2 <= f)
            } else {
                usize::MAX
            };
            s.add_part(i, index);
        } else if !moved {
            if s.studio.active {
                s.add_part(i, usize::MAX)
            } else {
                s.select(i)
            }
        }
    } else if moved {
        s.studio.ghost = Some((
            x,
            if drop {
                "Insert clip".into()
            } else {
                "Drop on timeline".into()
            },
        ));
    }
}
pub fn monitor(s: &State, w: f32, h: f32) -> El {
    let st = &s.studio;
    let t = &st.doc;
    let (a, b) = t.output.edit().monitor(false, false);
    let scale = ((w - 30.) / a as f32).min((h - 86.) / b as f32);
    let mut view = if t.clips.is_empty() {
        col()
            .center()
            .gap(15.)
            .child(icon(&ADD, 34.).color(c(MINT)))
            .child(heading("Build a sequence"))
            .child(label(
                "Drag a video to the timeline or click a clip to add it.",
                13.,
                450.,
                DIM,
            ))
    } else if st.ready {
        el().key("sequence-view")
            .size(a as f32 * scale, b as f32 * scale)
            .pixels_fit(&st.pixels, SurfaceFit::Fit)
            .pointer_buttons([rune::PointerButton::Secondary])
            .cursor(if st.selecting {
                Cursor::Pointer
            } else {
                Cursor::Grab
            })
            .on_press(|s: &mut State| s.studio.toggle())
            .on_wheel(|s: &mut State, ev, tx| {
                if !ev.cancelled {
                    repair::zoom(s, ev.ticks.map_or(ev.dy * 0.0025, |n| n * 0.075));
                }
                tx.instant();
                true
            })
            .on_magnify(|s: &mut State, ev, tx| {
                repair::zoom(s, ev.delta);
                tx.instant();
                true
            })
            .on_drag(|s: &mut State, d: &mut Drag, tx| {
                if repair::look_drag(s, d, tx.button()) {
                    return;
                }
                let st = &mut s.studio;
                if st.selecting || d.data == -2. {
                    if !st.selecting || d.cancelled || d.escaped {
                        st.cancel_selection();
                        return;
                    }
                    let point = glam::Vec2::new(d.x / d.w, d.y / d.h);
                    if d.phase == Phase::Down {
                        if tx.button() != rune::PointerButton::Primary {
                            return;
                        }
                        d.data = -2.;
                        d.data_xy = point.to_array();
                    }
                    if d.data != -2. {
                        return;
                    }
                    let bounds = rosmo::track::rect(glam::Vec2::from_array(d.data_xy), point);
                    st.selection = Some(bounds);
                    if d.phase == Phase::Up {
                        if (bounds[2] - bounds[0]) * d.w < 6. || (bounds[3] - bounds[1]) * d.h < 6.
                        {
                            st.selection = None;
                            st.message = "Drag a larger box around the subject".into();
                        } else {
                            s.track_shot(bounds);
                        }
                    }
                    return;
                }
                if d.cancelled || d.escaped {
                    st.cancel_view();
                    return;
                }
                if d.phase == Phase::Down {
                    d.data = -1.;
                    if let Some((index, _, cam)) = st.camera() {
                        d.data = index as f32;
                        d.data_rect = cam;
                        d.data_xy = [0., 0.];
                    }
                    return;
                }
                if d.data < 0. || (d.data_xy[0] == 0. && d.dx.hypot(d.dy) <= 4.) {
                    return;
                }
                d.data_xy[0] = 1.;
                let mut cam = d.data_rect;
                cam[0] = wrap(cam[0] - d.dx * cam[3] / d.w);
                cam[1] = (cam[1] + d.dy * cam[3] / d.w).clamp(-90., 90.);
                st.adjust_view(d.data as usize, cam, d.phase == Phase::Up);
            })
    } else {
        label("Preparing sequence…", 14., 500., DIM)
    };
    if let Some([l, top, r, bottom]) = st.selection {
        let (vw, vh) = (a as f32 * scale, b as f32 * scale);
        view = view.child(
            el().absolute(vw * l, vh * top)
                .size(vw * (r - l), vh * (bottom - top))
                .border(2., c(BLUE))
                .radius(4.)
                .fill(c(BLUE).alpha(0.12)),
        );
    } else if st.ready
        && !st.selecting
        && s.show_box
        && st.tab == 3
        && let Some([l, top, r, bottom]) = st.tracked_box
        && r > l
        && bottom > top
    {
        let (vw, vh) = (a as f32 * scale, b as f32 * scale);
        view = view.child(
            el().absolute(vw * l, vh * top)
                .size(vw * (r - l), vh * (bottom - top))
                .border(2., c(BLUE))
                .radius(4.),
        );
    }
    col()
        .size(w, h)
        .fill(c(BG))
        .child(
            row()
                .w_full()
                .h(42.)
                .px(18.)
                .center_y()
                .gap(12.)
                .child(label("Sequence", 14., 600., LIGHT))
                .child(mono(format!("{} clips", t.clips.len()), 12., MINT))
                .child(spacer())
                .child(mono(format!("{a} × {b}   {:.2} fps", t.fps), 11., DIM)),
        )
        .child(col().size(w, h - 86.).center().child(view))
        .child(row().h(44.).px(16.).center_y().child(label(
            if st.message.is_empty() {
                if t.locate(st.frame, st.index)
                    .is_some_and(|(i, f)| t.clips[i].edit.tracking_at(f))
                {
                    "Drag the blue track ends to trim   ·   Camera for follow settings".into()
                } else {
                    "Drag to reframe   ·   Scroll to zoom   ·   K for a key   ·   Space to play"
                        .into()
                }
            } else {
                abbreviated(&st.message, ((w - 32.) / 7.) as usize)
            },
            12.,
            500.,
            if st.message.is_empty() { DIM } else { MINT },
        )))
}
pub(super) fn step(
    name: &'static str,
    value: String,
    action: impl Fn(&mut State, i32) + Copy + 'static,
) -> El {
    row()
        .w_full()
        .center_y()
        .gap(6.)
        .child(label(name, 12., 500., DIM))
        .child(spacer())
        .child(btn(&format!("less-{name}"), "−", move |s| action(s, -1)))
        .child(mono(value, 12., LIGHT))
        .child(btn(&format!("more-{name}"), "+", move |s| action(s, 1)))
}
pub fn inspector(s: &State, h: f32) -> El {
    let st = &s.studio;
    let t = &st.doc;
    let i = st.index;
    if let Some((rev, log)) = &st.history {
        let mut list = col()
            .key(format!("revisions-{rev}"))
            .scroll(ScrollSpec::default())
            .w(RIGHT)
            .h(h - 64.)
            .px(PAD)
            .py(10.)
            .gap(12.);
        for (title, entries, redo) in [("Undo", &log.undo, false), ("Redo", &log.redo, true)] {
            list = list.child(heading(&format!("{title}   ·   {}", entries.len())));
            if let Some(last) = entries.last() {
                list = list.child(btn(
                    &format!("history-{title}"),
                    &format!("{title}  {}", abbreviated(&last.action, 21)),
                    move |s| s.studio.restore(redo),
                ));
                for e in entries.iter().rev().skip(1) {
                    list = list.child(
                        row()
                            .w_full()
                            .gap(10.)
                            .center_y()
                            .child(mono(format!("r{}", e.revision), 12., DIM))
                            .child(label(abbreviated(&e.action, 25), 13., 500., LIGHT)),
                    );
                }
            } else {
                list = list.child(label("No changes", 13., 450., DIM));
            }
        }
        return col()
            .size(RIGHT, h)
            .fill(c(PANEL))
            .child(
                row()
                    .w_full()
                    .px(PAD)
                    .h(63.)
                    .center_y()
                    .child(label(format!("History   ·   r{rev}"), 15., 600., MINT))
                    .child(spacer())
                    .child(btn("history-close", "Done", |s| s.studio.history = None)),
            )
            .child(line())
            .child(list);
    }
    let mut pane = col()
        .key(format!("seq-tools{}-{}", st.tab, s.fx_open))
        .scroll(ScrollSpec::default())
        .w(RIGHT)
        .h(h - 63.)
        .px(PAD)
        .py(7.)
        .gap(11.);
    match st.tab {
        0 if st.curve.open && i < t.clips.len() => pane = speed::panel(s, pane, i),
        0 => {
            if let Some(part) = t.clips.get(i) {
                pane = pane
                    .child(heading(&format!("{:02}   {}", i + 1, short(&part.source))))
                    .child(mono(
                        format!(
                            "{:.2} s   ·   {:.2} fps",
                            part.len_at(t.fps) as f64 / t.fps,
                            part.fps
                        ),
                        12.,
                        MINT,
                    ))
                    .child(btn(
                        "speed-curve",
                        if part.curve.is_empty() {
                            "Speed curve…"
                        } else {
                            "Edit speed curve…"
                        },
                        |s| {
                            s.studio.curve.open = true;
                            s.studio.curve.selected = 0;
                        },
                    ));
                if part.curve.is_empty() {
                    pane = pane.child(step("Speed", format!("{}×", part.speed), move |s, d| {
                        let speed = s.studio.doc.clips[i].speed;
                        let rates = [0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4., 6., 8.];
                        let next = if d > 0 {
                            rates.into_iter().find(|&v| v > speed)
                        } else {
                            rates.into_iter().rev().find(|&v| v < speed)
                        };
                        if let Some(speed) = next {
                            s.studio.change(Change::Speed { index: i, speed });
                        }
                    }));
                } else {
                    pane = pane.child(mono(
                        format!("Variable speed  ·  {} points", part.visible_curve().len()),
                        12.,
                        MINT,
                    ));
                }
                pane = pane
                    .child(step("In frame", part.start.to_string(), move |s, d| {
                        s.studio.change(Change::Trim {
                            index: i,
                            start: Some(
                                s.studio.doc.clips[i]
                                    .start
                                    .saturating_add_signed(d as isize),
                            ),
                            end: None,
                        })
                    }))
                    .child(step(
                        "Out (exclusive)",
                        part.end.to_string(),
                        move |s, d| {
                            s.studio.change(Change::Trim {
                                index: i,
                                end: Some(
                                    s.studio.doc.clips[i].end.saturating_add_signed(d as isize),
                                ),
                                start: None,
                            })
                        },
                    ))
                    .child(step(
                        "Clip audio",
                        format!("{}%", part.volume),
                        move |s, d| {
                            s.studio.change(Change::Volume {
                                index: i,
                                volume: (s.studio.doc.clips[i].volume + d as f32 * 5.)
                                    .clamp(0., 200.),
                            })
                        },
                    ))
                    .child(line());
                if i + 1 < t.clips.len() {
                    pane = pane.child(heading("Transition to next clip"));
                    let incoming = i.checked_sub(1).map_or(0, |prev| t.clips[prev].join.frames);
                    let next = &t.clips[i + 1];
                    let limit = (part.len_at(t.fps) - incoming)
                        .min(next.len_at(t.fps) - next.join.frames)
                        - 1;
                    let default = ((t.fps * 0.5).round() as usize).min(limit / 3).max(1);
                    let frames = if part.join.frames > 0 {
                        part.join.frames
                    } else {
                        default
                    };
                    let mut grid = col().gap(4.);
                    for choices in Kind::GRID {
                        if choices[0] == Kind::WhipLeft {
                            if t.output.format == 3 {
                                break;
                            }
                            grid = grid.child(heading("360° camera transitions"));
                        }
                        let mut r = row().gap(4.);
                        for kind in choices {
                            let on = kind == part.join.kind;
                            r = r.child(
                                base(&format!("join-{}", kind.label()), kind.label())
                                    .w((TRACK - 12.) / 4.)
                                    .fill(c(if on { MINT } else { FAINT }))
                                    .hover(c(if on { 0xa2ffe6 } else { LINE }))
                                    .child(label(
                                        kind.label(),
                                        11.,
                                        550.,
                                        if on { INK } else { LIGHT },
                                    ))
                                    .on_press(move |s: &mut State| {
                                        s.studio.transition(kind, frames)
                                    }),
                            );
                        }
                        grid = grid.child(r);
                    }
                    pane =
                        pane.child(grid)
                            .child(btn("preview-transition", "Play transition", |s| {
                                s.studio.preview_transition()
                            }));
                    if part.join.kind != Kind::Cut {
                        pane = pane.child(step(
                            "Overlap",
                            format!(
                                "{} f · {:.2} s",
                                part.join.frames,
                                part.join.frames as f64 / t.fps
                            ),
                            move |s, d| {
                                let j = s.studio.doc.clips[i].join;
                                s.studio
                                    .transition(j.kind, j.frames.saturating_add_signed(d as isize));
                            },
                        ));
                    }
                } else {
                    pane = pane.child(label("Add another clip for a transition.", 12., 450., DIM));
                }
                pane = pane.child(heading("Shot color"));
                if i > 0 {
                    pane = pane.child(btn("match-color", "Copy color from previous", move |s| {
                        s.studio.change(Change::CopyColor {
                            index: i,
                            from: i - 1,
                        })
                    }));
                }
                for (j, name) in [
                    "Exposure EV",
                    "Contrast",
                    "Saturation",
                    "Warmth",
                    "Tint",
                    "Shadows",
                    "Highlights",
                    "LUT %",
                ]
                .into_iter()
                .enumerate()
                {
                    if j == 7 && part.edit.lut.is_none() {
                        continue;
                    }
                    let value = part
                        .edit
                        .grade
                        .get(j)
                        .copied()
                        .unwrap_or(part.edit.lut_strength);
                    pane = pane.child(step(name, format!("{value:+.1}"), move |s, d| {
                        let Some(shot) = s.studio.doc.clips.get(i) else {
                            return;
                        };
                        let current = shot
                            .edit
                            .grade
                            .get(j)
                            .copied()
                            .unwrap_or(shot.edit.lut_strength);
                        let (lo, hi, unit) = match j {
                            0 => (-3., 3., 0.1),
                            7 => (0., 100., 5.),
                            _ => (-100., 100., 2.),
                        };
                        let v = ((current + unit * d as f32) * 10.).round() / 10.;
                        let v = v.clamp(lo, hi);
                        if current == v {
                            return;
                        }
                        let field = |n| (j == n).then_some(v);
                        s.studio.change(Change::Grade {
                            index: i,
                            exposure: field(0),
                            contrast: field(1),
                            saturation: field(2),
                            warmth: field(3),
                            tint: field(4),
                            shadows: field(5),
                            highlights: field(6),
                            strength: field(7),
                        })
                    }));
                }
                pane = pane
                    .child(heading("Default keyframe easing"))
                    .child(segment(
                        "sequence-ease",
                        ["Smooth", "Linear", "In", "Out", "Hold"],
                        part.edit.easing,
                        |s, i| {
                            s.studio.change(Change::Motion {
                                index: s.studio.index,
                                easing: Some(i),
                                blur: None,
                            })
                        },
                    ))
                    .child(heading("Camera motion blur"))
                    .child(segment(
                        "sequence-blur",
                        ["Off", "90°", "180°", "360°"],
                        part.edit.blur,
                        |s, i| {
                            s.studio.change(Change::Motion {
                                index: s.studio.index,
                                easing: None,
                                blur: Some(i),
                            })
                        },
                    ));
                pane = pane
                    .child(btn("duplicate-part", "Duplicate shot", move |s| {
                        s.studio.change(Change::Duplicate { index: i })
                    }))
                    .child(btn("remove-part", "Remove from timeline", move |s| {
                        s.studio.change(Change::Remove { index: i })
                    }));
            } else {
                pane = pane.child(heading("No clips yet")).child(label(
                    "Select a video in Media to begin.",
                    12.,
                    450.,
                    DIM,
                ));
            }
        }
        1 => {
            pane = pane
                .child(heading("Sequence music"))
                .child(btn_music(t.music.is_some()));
            if let Some(m) = &t.music {
                pane = pane
                    .child(label(project_title(&m.path, 29), 13., 550., 0xcbbcff))
                    .child(step("Volume", format!("{}%", m.volume), |s, d| {
                        s.studio.update(|t| {
                            if let Some(m) = &mut t.music {
                                m.volume = (m.volume + 5. * d as f64).clamp(0., 200.)
                            }
                        })
                    }))
                    .child(step("Start", format!("{:.2}s", m.start), |s, d| {
                        s.studio.update(|t| {
                            if let Some(m) = &mut t.music {
                                m.start = (m.start + 0.1 * d as f64).max(0.)
                            }
                        })
                    }))
                    .child(step("Fade in", format!("{:.1}s", m.fade_in), |s, d| {
                        s.studio.update(|t| {
                            if let Some(m) = &mut t.music {
                                m.fade_in = (m.fade_in + 0.1 * d as f64).max(0.)
                            }
                        })
                    }))
                    .child(step("Fade out", format!("{:.1}s", m.fade_out), |s, d| {
                        s.studio.update(|t| {
                            if let Some(m) = &mut t.music {
                                m.fade_out = (m.fade_out + 0.1 * d as f64).max(0.)
                            }
                        })
                    }))
                    .child(label("Drag the purple edges to trim.", 12., 450., DIM))
                    .child(btn("remove-music", "Remove music", |s| {
                        s.studio.change(Change::ClearMusic)
                    }));
            } else {
                pane = pane.child(label("Music starts at the playhead.", 12., 450., DIM));
            }
        }
        3 if s.fx_open && t.output.format != 3 && !t.clips.is_empty() => {
            pane = pane.child(fx::panel(s))
        }
        3 => {
            if let Some((index, seed)) = t.locate(st.frame, st.index)
                && s.job.is_none()
                && t.output.format != 3
            {
                let part = &t.clips[index];
                let tool = crate::track::Tool::at(&part.edit, part.start..part.end, seed);
                let title = if st.selecting {
                    "Cancel selection"
                } else if matches!(tool, crate::track::Tool::Add(..)) {
                    "Add subject"
                } else if t.clips[index].edit.tracking.is_some() {
                    "Replace track"
                } else {
                    "Track subject"
                };
                let mut controls = row().gap(6.).child(btn("shot-track", title, move |s| {
                    s.studio.arm_subject(index, tool)
                }));
                if s.model.is_some() {
                    controls = controls.child(btn(
                        "shot-assist",
                        if s.assisted { "AI on" } else { "AI off" },
                        |s| s.assisted = !s.assisted,
                    ));
                }
                pane = pane.child(controls);
                if st.selecting {
                    pane = pane.child(repair::search_buttons(s));
                }
                pane = pane
                    .child(fx::button(t.clips[index].edit.effects.len()))
                    .child(step(
                        "FPV bank",
                        format!("{:.0}%", t.clips[index].edit.bank),
                        move |s, d| {
                            let Some(part) = s.studio.doc.clips.get(index) else {
                                return;
                            };
                            let strength = (part.edit.bank + 5. * d as f32).clamp(0., 100.);
                            if strength != part.edit.bank {
                                s.studio.change(Change::Bank { index, strength });
                            }
                        },
                    ));
            }
            if let Some((index, frame, _)) = st.camera() {
                let part = &t.clips[index];
                if let Some(track) = part.edit.nearby(frame) {
                    pane = pane.child(heading("Manual framing")).child(repair::panel(
                        s,
                        Some(index),
                        track,
                    ));
                }
                let keys = part.visible_keys();
                let keyed = keys.binary_search_by_key(&frame, |k| k.0).is_ok();
                pane = pane
                    .child(
                        row()
                            .center_y()
                            .child(heading(&format!(
                                "{:02}   {}",
                                index + 1,
                                short(&part.source)
                            )))
                            .child(spacer())
                            .child(mono(format!("{} keys", keys.len()), 11., MINT)),
                    )
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .gap(6.)
                            .child(tool("prev-key", "Previous camera key", &BACK, |s| {
                                s.studio.jump_key(false)
                            }))
                            .child(
                                base("shot-key", "Toggle camera key")
                                    .grow(1.)
                                    .fill(c(if keyed { 0x234841 } else { FAINT }))
                                    .child(icon(&KEY, 15.).color(c(MINT)))
                                    .child(label(
                                        if keyed { "Remove key" } else { "Add key" },
                                        12.,
                                        600.,
                                        LIGHT,
                                    ))
                                    .on_press(|s: &mut State| s.studio.camera_key(false)),
                            )
                            .child(tool("next-key", "Next camera key", &NEXT, |s| {
                                s.studio.jump_key(true)
                            })),
                    )
                    .child(
                        row()
                            .center_y()
                            .gap(8.)
                            .child(btn("shot-fix", "Fix here", |s| s.studio.camera_key(true)))
                            .child(label("Return within 2 s", 11., 450., DIM)),
                    )
                    .child(line());
                pane = connection::panel(
                    s,
                    pane,
                    Some(index),
                    &part.edit,
                    frame,
                    part.start..part.end,
                );
                for (k, (name, lo, hi)) in [
                    ("Pan", -180., 180.),
                    ("Tilt", -90., 90.),
                    ("Roll", -180., 180.),
                    ("Field of view", 35., 175.),
                ]
                .into_iter()
                .enumerate()
                {
                    pane = pane.child(slider(s, name, k, lo, hi));
                }
                if part.edit.tracking.is_none() && keys.is_empty() && part.len_at(t.fps) > 1 {
                    pane = pane.child(line()).child(heading("Camera moves"));
                    pane = pane.child(moves(Some(index)));
                }
                pane = pane
                    .child(heading("Default keyframe easing"))
                    .child(segment(
                        "camera-ease",
                        ["Smooth", "Linear", "In", "Out", "Hold"],
                        part.edit.easing,
                        |s, v| {
                            if let Some((index, _, _)) = s.studio.camera() {
                                s.studio.change(Change::Motion {
                                    index,
                                    easing: Some(v),
                                    blur: None,
                                });
                            }
                        },
                    ));
            } else if t.output.format != 3
                && let Some((index, frame)) = t.locate(st.frame, st.index)
                && let Some(track) = t.clips[index].edit.nearby(frame)
            {
                let cut = &t.clips[index];
                let active = track.contains(frame);
                let at = track.start;
                let apply = move |s: &mut State, mut settings: Follow| {
                    settings.at = Some(at);
                    s.studio.change(Change::Follow { index, settings })
                };
                let (smooth, ease) = (track.smooth, track.ease_seconds);
                let handles = cut.edit.handles(cut.edit.nearest(frame).unwrap()).unwrap();
                let (first, limit) = (handles.start, handles.end);
                pane = pane
                    .child(heading("Subject tracking"))
                    .child(repair::panel(s, Some(index), track))
                    .child(label(
                        if track.estimated(frame) {
                            "Estimated position"
                        } else if active {
                            "Following subject"
                        } else {
                            "Outside tracking range"
                        },
                        12.,
                        550.,
                        if active && !track.estimated(frame) {
                            MINT
                        } else {
                            0xffbf75
                        },
                    ))
                    .child(mono(
                        cut.output_range(track.start..track.end, t.fps).map_or_else(
                            || "No overlap with this shot".into(),
                            |range| {
                                let first = t.spans()[index].start;
                                format!(
                                    "{}  –  {}",
                                    timestamp(first + range.start, t.fps),
                                    timestamp(first + range.end - 1, t.fps)
                                )
                            },
                        ),
                        11.,
                        DIM,
                    ))
                    .child(follow_axes(track.start, track.mode, Some(index)))
                    .child(
                        row()
                            .gap(6.)
                            .child(btn("follow-from", "Start here", move |s| {
                                apply(
                                    s,
                                    Follow {
                                        start: Some(frame),
                                        ..Default::default()
                                    },
                                )
                            }))
                            .child(btn("follow-until", "End here", move |s| {
                                apply(
                                    s,
                                    Follow {
                                        end: Some(frame + 1),
                                        ..Default::default()
                                    },
                                )
                            }))
                            .child(tool(
                                "follow-reset",
                                "Restore tracking range",
                                &RESET,
                                move |s| {
                                    apply(
                                        s,
                                        Follow {
                                            start: Some(first),
                                            end: Some(limit),
                                            ..Default::default()
                                        },
                                    )
                                },
                            )),
                    )
                    .child(step("Smoothing", format!("{smooth:.0}%"), move |s, d| {
                        apply(
                            s,
                            Follow {
                                smooth: Some((smooth + d as f32 * 5.).clamp(0., 100.)),
                                ..Default::default()
                            },
                        )
                    }))
                    .child(step("Ease", format!("{ease:.2} s"), move |s, d| {
                        apply(
                            s,
                            Follow {
                                ease_seconds: Some((ease + d as f32 * 0.1).clamp(0., 5.)),
                                ..Default::default()
                            },
                        )
                    }))
                    .child(row().gap(6.).child(btn(
                        "show-track-box",
                        if s.show_box { "Hide box" } else { "Show box" },
                        |s| s.show_box = !s.show_box,
                    )))
                    .child(btn("bake-track", "Convert all tracks to keys", move |s| {
                        s.studio.change(Change::BakeTrack { index })
                    }))
                    .child(label("The source edit keeps its track.", 12., 450., DIM));
            } else {
                pane = pane.child(heading("Camera keys")).child(label(
                    if t.clips.is_empty() {
                        "Add a clip to begin."
                    } else {
                        "Choose a reframed output first."
                    },
                    12.,
                    450.,
                    DIM,
                ));
            }
        }
        _ => {
            let o = t.output;
            let (w, h) = o.edit().dimensions(false);
            pane = pane
                .child(heading("Canvas"))
                .child(segment(
                    "canvas",
                    ["16:9", "9:16", "1:1", "360°"],
                    o.format,
                    |s, n| s.studio.update(|t| t.output.format = n),
                ))
                .child(segment(
                    "size",
                    ["720", "1080", "1440", "4K"],
                    [0, 1, 3, 2][o.size as usize],
                    |s, n| {
                        s.studio
                            .update(|t| t.output.size = [0, 1, 3, 2][n as usize])
                    },
                ))
                .child(segment("codec", ["H.264", "HEVC"], o.hevc as u8, |s, n| {
                    s.studio.update(|t| t.output.hevc = n == 1)
                }))
                .child(segment(
                    "encoder",
                    ["Software", "Hardware"],
                    o.hardware as u8,
                    |s, n| s.studio.update(|t| t.output.hardware = n == 1),
                ))
                .child(segment(
                    "quality",
                    ["Draft", "Balanced", "Master"],
                    o.quality,
                    |s, n| s.studio.update(|t| t.output.quality = n),
                ))
                .child(mono(
                    format!("{w} × {h}   ·   {:.2} s", t.total() as f64 / t.fps),
                    13.,
                    MINT,
                ))
                .child(label("One MP4 in the project folder", 12., 450., DIM));
        }
    }
    col()
        .size(RIGHT, h)
        .fill(c(PANEL))
        .child(row().w_full().h(60.).center().child(segment(
            "seq-tab",
            ["Clip", "Camera", "Music", "Output"],
            [0, 2, 3, 1][st.tab as usize],
            |s, n| {
                s.studio.cancel_selection();
                s.studio.tab = [0, 3, 1, 2][n as usize];
            },
        )))
        .child(line())
        .child(pane)
}
fn drag(s: &mut State, d: &mut Drag) {
    let extra = fx::extra(s);
    if !d.cancelled
        && !d.escaped
        && (if d.phase == Phase::Down {
            (103.0..103. + extra).contains(&d.y)
        } else {
            d.data >= 10.
        })
    {
        return fx::drag(s, d);
    }
    let st = &mut s.studio;
    if d.cancelled || d.escaped {
        st.ghost = None;
        return;
    }
    let spans = st.doc.spans();
    if spans.is_empty() {
        return;
    }
    let to_frame = |x: f32| st.left + (x.clamp(0., d.w) / d.w * st.span() as f32) as usize;
    let edge_frame = to_frame(d.x);
    let f = edge_frame.min(st.doc.total() - 1);
    let span = st.span();
    let left = st.left;
    let at = |f: usize| (f as f32 - left as f32) / span as f32 * d.w;
    let hit = |f| {
        spans
            .windows(2)
            .take_while(|pair| f >= (pair[0].end + pair[1].start) / 2)
            .count()
    };
    if d.phase == Phase::Down {
        st.stop();
        let i = hit(f);
        d.data = 0.;
        if (80.0..103.).contains(&d.y) && st.doc.output.format != 3 {
            st.tab = 3;
            s.fx_open = false;
            let mut best = 9.;
            for (index, (part, p)) in st.doc.clips.iter().zip(&spans).enumerate() {
                if p.end < left || p.start > left + span {
                    continue;
                }
                if part.edit.tracking.is_some() {
                    for (n, t) in part.edit.subjects().enumerate() {
                        let Some(range) = part.output_range(t.start..t.end, st.doc.fps) else {
                            continue;
                        };
                        for (mode, edge) in [(8., range.start), (9., range.end)] {
                            let distance = (d.x - at(p.start + edge)).abs();
                            if distance < best
                                || (distance == best && mode == 8. && d.x >= at(p.start + edge))
                            {
                                best = distance;
                                d.data_xy[0] = n as f32;
                                st.index = index;
                                d.data = mode;
                            }
                        }
                    }
                }
                for &(key, _) in part.visible_keys() {
                    if part.edit.tracking_at(key) {
                        continue;
                    }
                    let x = at(p.start + part.local_frame(key, st.doc.fps));
                    if (x - d.x).abs() < best {
                        best = (x - d.x).abs();
                        st.index = index;
                        d.data = 7.;
                        // Split the source frame over two floats for long recordings.
                        d.data_xy = [(key >> 16) as f32, (key & 65535) as f32];
                    }
                }
            }
            if d.data == 0.
                && st
                    .doc
                    .locate(f, i)
                    .is_some_and(|(n, f)| st.doc.clips[n].edit.connection(f).is_some())
            {
                s.curve_open = true;
            }
        } else if (29.0..80.).contains(&d.y) {
            st.index = i;
            st.tab = 0;
            let first = if i == 0 {
                0
            } else {
                (spans[i].start + spans[i - 1].end) / 2
            };
            let last = if i + 1 == spans.len() {
                spans[i].end
            } else {
                (spans[i].end + spans[i + 1].start) / 2
            };
            d.data = if (d.x - at(first)).abs() < 10. {
                1.
            } else if (at(last) - d.x).abs() < 10. {
                2.
            } else {
                3.
            };
        } else if (103. + extra..137. + extra).contains(&d.y)
            && let Some(m) = &st.doc.music
        {
            let a = at((m.start * st.doc.fps) as usize);
            let b = at(((m.start + m.duration) * st.doc.fps) as usize).min(d.w);
            if d.x >= a - 2. && d.x <= b + 2. {
                st.tab = 1;
                d.data = if d.x - a < 10. {
                    4.
                } else if b - d.x < 10. {
                    5.
                } else {
                    6.
                };
            }
        }
    }
    if d.data == 0. {
        st.index = hit(f);
        st.seek(f);
        return;
    }
    let i = st.index;
    let c = &st.doc.clips[i];
    if d.data == 8. || d.data == 9. {
        let n = d.data_xy[0] as usize;
        let Some(track) = c.edit.subject(n) else {
            return;
        };
        let start = d.data == 8.;
        let p = spans[i];
        let edge = edge_frame.clamp(p.start, p.end);
        let target = if start {
            edge.min(p.end - 1)
        } else {
            edge.saturating_sub(1).max(p.start)
        };
        let source = c.source_frame(target - p.start, st.doc.fps);
        let limits = c.edit.handles(n).unwrap();
        let bound = if start {
            source.clamp(limits.start, track.end - 1)
        } else {
            (source + 1).clamp(track.start + 1, limits.end)
        };
        if d.phase == Phase::Move {
            st.ghost = Some((
                d.window[0],
                format!("Track  {}", timestamp(target, st.doc.fps)),
            ));
        } else if d.phase == Phase::Up {
            st.ghost = None;
            if d.dx.abs() >= 3. {
                st.change(Change::Follow {
                    index: i,
                    settings: Follow {
                        at: Some(track.start),
                        start: start.then_some(bound),
                        end: (!start).then_some(bound),
                        ..Default::default()
                    },
                });
            }
            st.seek(target);
        }
        return;
    }
    if d.data == 7. {
        let key = ((d.data_xy[0] as usize) << 16) | d.data_xy[1] as usize;
        let old = spans[i].start + c.local_frame(key, st.doc.fps);
        let target = if d.dx.abs() < 3. {
            old
        } else {
            f.clamp(spans[i].start, spans[i].end - 1)
        };
        let to = c.source_frame(target - spans[i].start, st.doc.fps);
        match d.phase {
            Phase::Move => st.ghost = Some((d.window[0], timestamp(target, st.doc.fps))),
            Phase::Up => {
                st.ghost = None;
                if target != old && to != key {
                    st.change(Change::MoveKeyframe {
                        index: i,
                        frame: key,
                        to,
                    });
                    if !st.message.is_empty() {
                        return;
                    }
                }
                st.seek(target);
            }
            _ => {}
        }
        return;
    }
    let dt = d.dx as f64 / d.w as f64 * st.span() as f64 / st.doc.fps;
    let start = c.shift_boundary(c.start, dt).min(c.end - 1);
    let end = c.shift_boundary(c.end, dt).clamp(c.start + 1, c.frames);
    let mode = d.data as u8;
    if d.phase == Phase::Move {
        let name = match mode {
            1 => format!("In  {start}"),
            2 => format!("Out  {end}"),
            3 => format!("Move to {}", hit(f) + 1),
            _ => format!("Music  {dt:+.2}s"),
        };
        st.ghost = Some((d.window[0], name));
        return;
    }
    if d.phase != Phase::Up {
        return;
    }
    st.ghost = None;
    if d.dx.abs() < 3. {
        st.seek(f);
        return;
    }
    match mode {
        1 | 2 => {
            st.change(Change::Trim {
                index: i,
                start: (mode == 1).then_some(start),
                end: (mode == 2).then_some(end),
            });
            if st.message.is_empty() {
                let p = st.doc.spans()[i];
                st.seek(if mode == 1 { p.start } else { p.end - 1 });
            }
        }
        3 => {
            let to = hit(f);
            if i != to {
                st.change(Change::Move { index: i, to });
            }
        }
        _ => {
            if let Some(m) = &st.doc.music {
                let mut m = m.clone();
                match mode {
                    4 => {
                        let diff = dt.clamp(-m.offset.min(m.start), (m.duration - 0.001).max(0.));
                        m.offset += diff;
                        m.start += diff;
                        m.duration -= diff;
                    }
                    5 => {
                        m.duration = (m.duration.min(st.doc.total() as f64 / st.doc.fps - m.start)
                            + dt)
                            .max(0.001)
                    }
                    _ => m.start = (m.start + dt).max(0.),
                }
                st.change(Change::Music {
                    path: m.path,
                    start: Some(m.start),
                    offset: Some(m.offset),
                    duration: Some(m.duration),
                    volume: Some(m.volume),
                    fade_in: Some(m.fade_in),
                    fade_out: Some(m.fade_out),
                });
            }
        }
    }
}
pub fn timeline(s: &State, w: f32) -> El {
    let extra = fx::extra(s);
    let st = &s.studio;
    let t = &st.doc;
    let width = w - 40.;
    let total = t.total();
    let span = st.span();
    let at = |f: usize| (f as f32 - st.left as f32) / span as f32 * width;
    let controls = row()
        .w_full()
        .h(54.)
        .px(20.)
        .gap(8.)
        .center_y()
        .child(mono(timestamp(st.frame, t.fps), 14., MINT))
        .child(mono(format!("/ {}", timestamp(total, t.fps)), 12., DIM))
        .child(spacer())
        .child(tool(
            "seq-audio",
            "Monitor audio",
            if st.muted { &MUTE } else { &SOUND },
            |s| s.studio.mute(),
        ))
        .child(tool("seq-prev", "Previous frame", &BACK, |s| {
            s.studio.seek(s.studio.frame.saturating_sub(1))
        }))
        .child(
            base("seq-play", "Play sequence")
                .size(36., 36.)
                .radius(18.)
                .fill(c(MINT))
                .child(icon(if st.playing.is_some() { &PAUSE } else { &PLAY }, 18.).color(c(INK)))
                .on_press(|s: &mut State| s.studio.toggle()),
        )
        .child(tool("seq-next", "Next frame", &NEXT, |s| {
            s.studio.seek(s.studio.frame + 1)
        }))
        .child(spacer())
        .child(tool("sequence-key", "Toggle camera key (K)", &KEY, |s| {
            s.studio.camera_key(false)
        }))
        .child(btn("split", "Split  S", |s| s.studio.split()))
        .child(btn("seq-music", "+ Music", |s| s.studio.tab = 1))
        .child(btn("zoom-out", "−", |s| s.studio.scale(false)))
        .child(mono(format!("{}×", st.zoom), 11., DIM))
        .child(btn("zoom-in", "+", |s| s.studio.scale(true)));
    let mut bar = el()
        .key("sequence-track")
        .size(width, 144. + extra)
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut State, d: &mut Drag, _| drag(s, d));
    for k in 0..=10 {
        let x = k as f32 * width / 10.;
        let f = st.left + span * k / 10;
        bar = bar
            .child(
                mono(format!("{:.2}s", f as f64 / t.fps), 10., DIM)
                    .absolute(x.min(width - 48.), 1.),
            )
            .child(el().size(1., 112.).absolute(x, 19.).fill(c(LINE)));
    }
    let spans = t.spans();
    if total == 0 {
        bar = bar.child(
            row()
                .size(width, 67.)
                .absolute(0., 28.)
                .center()
                .radius(6.)
                .fill(c(FAINT))
                .border(1., c(LINE))
                .child(label("+   Drop project videos here", 14., 600., MINT)),
        );
    }
    for (i, p) in spans.iter().enumerate() {
        let cut = &t.clips[i];
        let x = if i == 0 {
            0.
        } else {
            at((p.start + spans[i - 1].end) / 2)
        };
        let y = if i + 1 == spans.len() {
            at(p.end)
        } else {
            at((p.end + spans[i + 1].start) / 2)
        };
        let a = x.max(0.);
        let len = y.min(width) - a - 2.;
        if len < 1. {
            continue;
        }
        let selected = i == st.index;
        let accent = if selected { MINT } else { BLUE };
        let mut tile = row()
            .size(len, 50.)
            .absolute(a, 29.)
            .radius(6.)
            .gap(9.)
            .center_y()
            .px(12.)
            .fill(c(if selected { 0x20463f } else { 0x243650 }))
            .border(if selected { 2. } else { 1. }, c(accent));
        if len > 206.
            && let Some(item) = s.items.iter().find(|v| v.path == cut.source)
        {
            tile = tile.child(
                el().size(68., 39.)
                    .radius(4.)
                    .pixels_fit(&item.cover, SurfaceFit::Fill),
            );
        }
        if len > 102. {
            tile = tile.child(
                col()
                    .gap(6.)
                    .child(label(
                        abbreviated(
                            &format!("{:02}  {}", i + 1, short(&cut.source)),
                            if len > 245. { 18 } else { 11 },
                        ),
                        12.,
                        600.,
                        LIGHT,
                    ))
                    .child(mono(
                        format!(
                            "{:.2} s  ·  {}",
                            (p.end - p.start) as f64 / t.fps,
                            if cut.curve.is_empty() {
                                format!("{}×", cut.speed)
                            } else {
                                "Curve".into()
                            }
                        ),
                        11.,
                        accent,
                    )),
            );
        } else if len > 35. {
            tile = tile.child(mono(format!("{}", i + 1), 11., accent));
        }
        bar = bar.child(tile);
        if len > 23. {
            for pos in [x + 4., y - 9.] {
                if pos >= 0. && pos < width - 3. {
                    bar = bar.child(
                        el().absolute(pos, 40.)
                            .size(3., 28.)
                            .radius(1.5)
                            .fill(c(accent)),
                    );
                }
            }
        }
        if cut.join.frames > 0 && y > 20. && y < width - 20. {
            let title = cut.join.kind.label();
            bar = bar.child(
                row()
                    .size(42., 19.)
                    .absolute(y - 21., 19.)
                    .center()
                    .radius(5.)
                    .fill(c(0xf2c280))
                    .child(label(title, 10., 650., INK)),
            );
        }
    }
    if total > 0 && t.output.format != 3 {
        bar = bar.child(
            el().size(width, 20.)
                .absolute(0., 81.)
                .radius(4.)
                .fill(c(0x1e2b30)),
        );
        let mut count = 0;
        let selected = t.locate(st.frame, st.index);
        for (index, (part, p)) in t.clips.iter().zip(&spans).enumerate() {
            if p.end < st.left || p.start > st.left + span {
                continue;
            }
            if part.edit.tracking.is_some() {
                for (n, track) in part.edit.subjects().enumerate() {
                    let Some(range) = part.output_range(track.start..track.end, t.fps) else {
                        continue;
                    };
                    count += 1;
                    let l = at(p.start + range.start);
                    let r = at(p.start + range.end);
                    let x = l.max(0.);
                    let len = r.min(width) - x;
                    if len > 0. {
                        bar = bar.child(
                            el().size(len, 18.)
                                .absolute(x, 82.)
                                .radius(4.)
                                .fill(c(0x254975)),
                        );
                        for [start, end] in track.gaps(part.start, part.end) {
                            if let Some(gap) = part.output_range(start..end, t.fps) {
                                let a = at(p.start + gap.start).max(0.);
                                let b = at(p.start + gap.end).min(width);
                                if b > a {
                                    bar = bar.child(
                                        el().size((b - a).max(1.), 4.)
                                            .absolute(a, 96.)
                                            .fill(c(repair::AMBER)),
                                    );
                                }
                            }
                        }
                        if len > 112. {
                            bar = bar.child(
                                label(format!("Subject {}", n + 1), 11., 550., LIGHT)
                                    .absolute(x + 10., 84.),
                            );
                        }
                        for pos in [l, r - 4.] {
                            if (0.0..=width - 4.).contains(&pos) {
                                bar = bar.child(
                                    el().size(4., 14.)
                                        .absolute(pos, 84.)
                                        .radius(2.)
                                        .fill(c(BLUE)),
                                );
                            }
                        }
                    }
                }
            }
            bar = connection::lane(
                bar,
                &part.edit,
                part.visible_keys(),
                |key| at(p.start + part.local_frame(key, t.fps)),
                width,
                83.,
                selected.filter(|(i, _)| *i == index).map(|(_, f)| f),
            );
            let mut last = -10.;
            for &(key, _) in part.visible_keys() {
                if part.edit.tracking_at(key) {
                    continue;
                }
                let f = p.start + part.local_frame(key, t.fps);
                let x = at(f);
                if !(0.0..=width).contains(&x) || (x - last < 5. && f != st.frame) {
                    continue;
                }
                last = x;
                let color = if f == st.frame {
                    LIGHT
                } else if index == st.index {
                    MINT
                } else {
                    BLUE
                };
                bar = bar.child(
                    icon(&KEY, 13.)
                        .color(c(color))
                        .absolute(x.clamp(6.5, width - 6.5) - 6.5, 84.),
                );
                count += 1;
            }
        }
        if count == 0 {
            bar = bar
                .child(label("Camera    ·    K to add a key", 11., 500., MINT).absolute(12., 84.));
        }
    }
    if extra > 0. {
        bar = bar.child(fx::lane(s, width));
    }
    bar = bar.child(
        el().size(width, 32.)
            .absolute(0., 103. + extra)
            .radius(5.)
            .fill(c(0x262432)),
    );
    if let Some(m) = &t.music {
        let a = at((m.start * t.fps) as usize).max(0.);
        let b = at(((m.start + m.duration) * t.fps) as usize).min(width);
        if b > a {
            let mut song = row()
                .size(b - a, 32.)
                .absolute(a, 103. + extra)
                .px(12.)
                .radius(5.)
                .center_y()
                .fill(c(0x55447b))
                .border(1., c(0xb19be5));
            if b - a > 130. {
                song = song.child(label(
                    project_title(&m.path, ((b - a - 25.) / 8.) as usize),
                    12.,
                    550.,
                    LIGHT,
                ));
            }
            bar = bar.child(song);
            if b - a > 18. {
                for x in [a + 4., b - 7.] {
                    bar = bar.child(
                        el().size(3., 17.)
                            .absolute(x, 111. + extra)
                            .fill(c(0xdbcaff)),
                    );
                }
            }
        }
    } else {
        bar = bar.child(
            label("Music   ·   Add a soundtrack in Music", 12., 500., 0xbba5e0)
                .absolute(12., 111. + extra),
        );
    }
    let x = at(st.frame).clamp(0., width);
    bar = bar
        .child(el().size(2., 122. + extra).absolute(x, 15.).fill(c(LIGHT)))
        .child(
            el().size(10., 7.)
                .absolute(x - 4., 12.)
                .radius(3.)
                .fill(c(LIGHT)),
        );
    let pan = el()
        .key("seq-pan")
        .size(width, 12.)
        .radius(5.)
        .fill(c(BG))
        .child(
            el().size(width * span as f32 / total.max(1) as f32, 12.)
                .absolute(width * st.left as f32 / total.max(1) as f32, 0.)
                .radius(5.)
                .fill(c(LINE)),
        )
        .on_drag(move |s: &mut State, d: &mut Drag, _| {
            s.studio.left = ((d.x / d.w * total as f32) as usize)
                .saturating_sub(span / 2)
                .min(total.saturating_sub(span));
        });
    col().size(w,height(s)).fill(c(PANEL)).child(controls).child(col().px(20.).gap(4.).child(bar).child(pan)
        .child(label("Drag clips to reorder    ·    S to split    ·    Drag diamonds to retime    ·    [  ] to jump between keys",11.,450.,DIM)))
}
