//! X is source time, Y is log₂ playback rate. The temporary curve lives
//! only for the gesture. Release commits one undoable timeline revision.
use super::*;
use rosmo::sequence::{Ramp, Segment};
use rune::{Shape, canvas};

const LEFT_EDGE: f32 = 42.;
const WIDTH: f32 = TRACK - LEFT_EDGE - 12.;
const HEIGHT: f32 = 150.;
fn x_of(c: &Segment, frame: usize) -> f32 {
    LEFT_EDGE + WIDTH * (frame - c.start) as f32 / (c.end - c.start) as f32
}
fn y_of(rate: f64) -> f32 {
    15. + (3. - rate.log2() as f32) * (HEIGHT - 30.) / 5.
}
fn rate_at(y: f32) -> f64 {
    let v = 2f64
        .powf((3. - (y - 15.) * 5. / (HEIGHT - 30.)) as f64)
        .clamp(0.25, 8.);
    (v * 20.).round() / 20.
}
fn commit(s: &mut State, index: usize, mut points: Vec<(usize, f64)>) {
    let st = &mut s.studio;
    st.curve.draft = None;
    if st
        .doc
        .clips
        .get(index)
        .is_some_and(|c| c.visible_curve() != points)
    {
        // Extending a fully populated curve can expose two extra trim
        // handles. Omit flat extensions that the sampler supplies implicitly.
        if points.len() > 32 && points[0].1 == points[1].1 {
            points.remove(0);
        }
        let n = points.len();
        if n > 32 && points[n - 1].1 == points[n - 2].1 {
            points.pop();
        }
        if points.len() > 32 {
            st.message = "Remove a point before changing this speed".into();
            return;
        }
        st.change(Change::SpeedRamp {
            index,
            points: Some(points),
            preset: None,
        })
    }
}
fn drag_point(s: &mut State, index: usize, d: &mut Drag) {
    let st = &mut s.studio;
    if d.cancelled || d.escaped || st.index != index {
        st.curve.draft = None;
        return;
    }
    let Some(c) = st.doc.clips.get(index) else {
        return;
    };
    let frame_at = |x: f32| {
        c.start
            + (((x - LEFT_EDGE) / WIDTH).clamp(0., 1.) as f64 * (c.end - c.start) as f64).round()
                as usize
    };
    if d.phase == Phase::Down {
        let mut points = c.visible_curve();
        let target = points
            .iter()
            .enumerate()
            .map(|(i, &(f, v))| (i, (x_of(c, f) - d.x).hypot(y_of(v) - d.y)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let i = if let Some((i, dist)) = target
            && dist < 12.
        {
            i
        } else {
            let f = frame_at(d.x);
            match points.binary_search_by_key(&f, |p| p.0) {
                Ok(i) => i,
                Err(i) if points.len() < 32 => {
                    points.insert(i, (f, rate_at(d.y)));
                    i
                }
                _ => {
                    st.message = "Remove a point before adding another".into();
                    return;
                }
            }
        };
        st.curve.selected = i;
        d.data_xy = [x_of(c, points[i].0), y_of(points[i].1)];
        st.curve.draft = Some((index, st.doc.revision, points));
    }
    let Some((shot, rev, points)) = &mut st.curve.draft else {
        return;
    };
    if *shot != index || *rev != st.doc.revision {
        st.curve.draft = None;
        return;
    }
    let i = st.curve.selected;
    if d.dx.abs() + d.dy.abs() > 1. {
        if i > 0 && i + 1 < points.len() {
            points[i].0 =
                frame_at(d.data_xy[0] + d.dx).clamp(points[i - 1].0 + 1, points[i + 1].0 - 1);
        }
        if d.dy.abs() > 1. {
            points[i].1 = rate_at(d.data_xy[1] + d.dy)
        }
    }
    if d.phase == Phase::Up {
        let points = st.curve.draft.take().unwrap().2;
        commit(s, index, points)
    }
}

fn graph(cut: &Segment, selected: usize, index: usize, frame: Option<usize>) -> El {
    let mut chart = el()
        .key("speed-graph")
        .size(TRACK, HEIGHT)
        .radius(8.)
        .fill(c(BG))
        .label("Drag speed points or click to add")
        .cursor(Cursor::Pointer);
    for v in [8., 4., 2., 1., 0.5, 0.25] {
        let y = y_of(v);
        chart = chart
            .child(
                mono(format!("{v}×"), 10., if v == 1. { LIGHT } else { DIM }).absolute(5., y - 6.),
            )
            .child(
                el().size(WIDTH, 1.)
                    .absolute(LEFT_EDGE, y)
                    .fill(c(if v == 1. { 0x566270 } else { LINE })),
            );
    }
    let mut curve = Vec::new();
    for p in cut.curve.windows(2) {
        let [(a, u), (b, v)] = [p[0], p[1]];
        // Draw even very short segments at their exact source positions.
        for n in 0..=24 {
            let t = n as f64 / 24.;
            curve.push([
                x_of(cut, a) + (x_of(cut, b) - x_of(cut, a)) * t as f32,
                y_of((u * u + t * (v * v - u * u)).sqrt()),
            ]);
        }
    }
    let mut area = curve.clone();
    area.extend([[LEFT_EDGE + WIDTH, HEIGHT - 8.], [LEFT_EDGE, HEIGHT - 8.]]);
    chart = chart.child(
        canvas(
            Shape::new()
                .fill(area, c(MINT).alpha(0.08))
                .stroke(curve, 2., c(MINT))
                .view_box(TRACK, HEIGHT),
        )
        .size(TRACK, HEIGHT)
        .absolute(0., 0.),
    );
    if let Some(f) = frame {
        chart = chart.child(
            el().absolute(x_of(cut, f), 6.)
                .size(1., HEIGHT - 12.)
                .fill(c(LIGHT).alpha(0.7)),
        );
    }
    for (j, &(f, v)) in cut.curve.iter().enumerate() {
        let r = if j == selected { 6. } else { 4.5 };
        chart = chart.child(
            el().size(2. * r, 2. * r)
                .absolute(x_of(cut, f) - r, y_of(v) - r)
                .radius(r)
                .border(1.5, c(if j == selected { LIGHT } else { MINT }))
                .fill(c(if j == selected { MINT } else { INK })),
        );
    }
    chart.on_drag(move |s: &mut State, d: &mut Drag, _| drag_point(s, index, d))
}

pub(super) fn panel(s: &State, mut pane: El, index: usize) -> El {
    let st = &s.studio;
    let src = &st.doc.clips[index];
    let mut cut = src.clone();
    cut.speed = 1.;
    cut.curve = st
        .curve
        .draft
        .as_ref()
        .filter(|p| p.0 == index && p.1 == st.doc.revision)
        .map(|p| p.2.clone())
        .unwrap_or_else(|| src.visible_curve());
    let n = cut.curve.len();
    let i = st.curve.selected.min(n - 1);
    let (frame, speed) = cut.curve[i];
    let source = st
        .doc
        .locate(st.frame, index)
        .filter(|p| p.0 == index)
        .map(|p| p.1);
    pane = pane
        .child(
            row()
                .center_y()
                .child(heading("Speed curve"))
                .child(spacer())
                .child(btn("curve-done", "Done", |s| {
                    s.studio.curve.open = false;
                    s.studio.curve.draft = None
                })),
        )
        .child(
            row()
                .center_y()
                .child(mono(
                    format!(
                        "{:.2} s → {:.2} s",
                        (src.end - src.start) as f64 / src.fps,
                        cut.len_at(st.doc.fps) as f64 / st.doc.fps
                    ),
                    12.,
                    MINT,
                ))
                .child(spacer())
                .child(btn("curve-reset", "Reset", move |s| {
                    s.studio.change(Change::Speed { index, speed: 1. })
                })),
        )
        .child(graph(&cut, i, index, source))
        .child(label(
            "Click to add a point. Drag to adjust.",
            12.,
            450.,
            DIM,
        ))
        .child(step("Point", format!("{} / {n}", i + 1), move |s, d| {
            s.studio.curve.selected = i.saturating_add_signed(d as isize).min(n - 1);
        }))
        .child(step("Speed", format!("{speed:.2}×"), move |s, d| {
            let mut p = s.studio.doc.clips[index].visible_curve();
            p[i].1 = ((p[i].1 * 20.).round() + d as f64).clamp(5., 160.) / 20.;
            commit(s, index, p);
        }));
    let interior = i > 0 && i + 1 < n;
    if interior {
        pane = pane.child(step("Source frame", frame.to_string(), move |s, d| {
            let mut p = s.studio.doc.clips[index].visible_curve();
            p[i].0 = frame
                .saturating_add_signed(d as isize)
                .clamp(p[i - 1].0 + 1, p[i + 1].0 - 1);
            commit(s, index, p);
        }));
    } else {
        pane = pane.child(label(
            format!(
                "Source frame {frame}   ·   {}",
                if i == 0 { "In" } else { "Out" }
            ),
            12.,
            500.,
            DIM,
        ));
    }
    let mut controls = row()
        .gap(6.)
        .child(btn("curve-seek", "Go to point", move |s| {
            let st = &mut s.studio;
            let f =
                st.doc.spans()[index].start + st.doc.clips[index].local_frame(frame, st.doc.fps);
            st.seek(f)
        }));
    if interior {
        controls = controls.child(btn("curve-remove", "Remove point", move |s| {
            let mut points = s.studio.doc.clips[index].visible_curve();
            points.remove(i);
            s.studio.curve.selected = i - 1;
            commit(s, index, points)
        }))
    }
    pane = pane.child(controls).child(line()).child(heading("Presets"));
    for pair in Ramp::GRID {
        let mut cells = row().gap(6.);
        for (name, preset) in pair {
            let on = preset
                .points(src.start, src.end)
                .is_ok_and(|p| p == cut.curve);
            cells = cells.child(
                base(&format!("ramp-{name}"), name)
                    .w((TRACK - 6.) / 2.)
                    .fill(c(if on { 0x21443f } else { FAINT }))
                    .child(label(name, 12., 550., if on { MINT } else { LIGHT }))
                    .on_press(move |s: &mut State| {
                        s.studio.curve.selected = 0;
                        s.studio.change(Change::SpeedRamp {
                            index,
                            preset: Some(preset),
                            points: None,
                        })
                    }),
            );
        }
        pane = pane.child(cells);
    }
    pane
}
