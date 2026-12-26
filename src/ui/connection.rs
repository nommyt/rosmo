//! Source-time camera easing, shared by the two inspectors. Drag updates
//! only the preview. Releasing a handle makes a single undoable edit.
use super::*;
use rosmo::{
    edit::{Curve, Move},
    sequence::Change,
};
use rune::{Shape, canvas};
use std::ops::Range;

const H: f32 = 122.;
const EDGE: f32 = 11.;
const W: f32 = TRACK - 2. * EDGE;
const HEIGHT: f32 = H - 2. * EDGE;
fn point(t: f32, v: f32) -> [f32; 2] {
    [EDGE + t * W, H - EDGE - v * HEIGHT]
}

#[derive(Clone, Copy)]
pub struct Draft {
    pub shot: Option<usize>,
    pub first: usize,
    end: usize,
    handle: usize,
    pub points: [f32; 4],
}
fn commit(s: &mut State, shot: Option<usize>, frame: usize, curve: Curve) {
    if let Some(index) = shot {
        s.studio.change(Change::Connection {
            index,
            frame,
            curve,
        })
    } else if s.edit.connection(frame).is_some_and(|m| m.frame == frame) {
        s.change(|e| {
            let _ = e.connect(frame, curve);
        });
    }
}

fn drag(s: &mut State, d: &mut Drag, shot: Option<usize>, m: Move) {
    if d.phase == Phase::Down {
        let p = m.curve.handles();
        let distance = |i: usize| {
            let [x, y] = point(p[i], p[i + 1]);
            (d.x - x).hypot(d.y - y)
        };
        let handle = if distance(0) <= distance(2) { 0 } else { 2 };
        d.data_xy = point(p[handle], p[handle + 1]);
        s.curve_drag = Some(Draft {
            shot,
            first: m.frame,
            end: m.end,
            handle,
            points: p,
        });
        return;
    }
    let Some(mut draft) = s.curve_drag.take() else {
        return;
    };
    let i = draft.handle;
    let index = draft.shot;
    let f = draft.first;
    let reset = |s: &mut State| {
        if let Some(index) = index {
            s.studio.preview_connection(index, f, None)
        } else {
            s.refresh()
        }
    };
    if d.cancelled
        || d.escaped
        || shot != index
        || m.frame != f
        || m.end != draft.end
        || (d.phase == Phase::Up && d.dx.abs() + d.dy.abs() < 1.)
    {
        reset(s);
        return;
    }
    let p = &mut draft.points;
    let (lo, hi) = if i == 0 { (0., p[2]) } else { (p[0], 1.) };
    p[i] = ((d.data_xy[0] + d.dx - EDGE) / W).clamp(lo, hi);
    p[i + 1] = ((H - EDGE - d.data_xy[1] - d.dy) / HEIGHT).clamp(0., 1.);
    let curve = Curve::Custom(*p);
    if d.phase == Phase::Up {
        commit(s, index, f, curve);
    } else {
        s.curve_drag = Some(draft);
        if let Some(index) = index {
            s.studio.preview_connection(index, f, Some(curve))
        } else {
            s.refresh()
        }
    }
}
fn graph(m: Move, shot: Option<usize>, t: f32) -> El {
    let mut chart = el()
        .key("camera-graph")
        .size(TRACK, H)
        .radius(7.)
        .fill(c(BG))
        .cursor(Cursor::Pointer)
        .label("Drag the start and end handles to shape camera progress");
    let [a, b, u, v] = m.curve.handles();
    let mut shape = Shape::new();
    for i in 0..=4 {
        let x = i as f32 / 4.;
        shape = shape
            .stroke(vec![point(0., x), point(1., x)], 1., c(FAINT))
            .stroke(vec![point(x, 0.), point(x, 1.)], 1., c(FAINT));
    }
    let step = matches!(m.curve, Curve::Hold | Curve::Jump);
    if !step {
        shape = shape
            .stroke(vec![point(0., 0.), point(a, b)], 1.5, c(BLUE))
            .stroke(vec![point(1., 1.), point(u, v)], 1.5, c(BLUE));
    }
    let path = if m.curve == Curve::Jump {
        vec![point(0., 0.), point(0., 1.), point(1., 1.)]
    } else if m.curve == Curve::Hold {
        vec![point(0., 0.), point(1., 0.), point(1., 1.)]
    } else {
        (0..=80)
            .map(|i| {
                let x = i as f32 / 80.;
                point(x, m.curve.sample(x))
            })
            .collect()
    };
    shape = shape.stroke(path, 2., c(MINT)).stroke(
        vec![point(t, 0.), point(t, 1.)],
        1.,
        c(LIGHT).alpha(0.55),
    );
    chart = chart.child(
        canvas(shape.view_box(TRACK, H))
            .size(TRACK, H)
            .absolute(0., 0.),
    );
    for ([x, y], r, color) in [
        (point(a, b), 5., BLUE),
        (point(u, v), 5., BLUE),
        (point(t, m.curve.sample(t)), 3.5, LIGHT),
    ] {
        if step && color == BLUE {
            continue;
        }
        chart = chart.child(
            el().size(r * 2., r * 2.)
                .radius(r)
                .absolute(x - r, y - r)
                .fill(c(color))
                .border(1., c(INK)),
        );
    }
    if step {
        chart
    } else {
        chart.on_drag(move |s: &mut State, d: &mut Drag, _| drag(s, d, shot, m))
    }
}

pub(super) fn panel(
    s: &State,
    mut pane: El,
    shot: Option<usize>,
    e: &Edit,
    f: usize,
    range: Range<usize>,
) -> El {
    let Some(mut m) = e
        .connection(f)
        .filter(|m| m.frame >= range.start && m.end < range.end)
    else {
        return pane;
    };
    if let Some(d) = s
        .curve_drag
        .filter(|d| d.shot == shot && d.first == m.frame && d.end == m.end)
    {
        m.curve = Curve::Custom(d.points);
        m.inherited = false;
    }
    let first = m.frame;
    let t = (f - first) as f32 / (m.end - first) as f32;
    let selected = if m.inherited { Curve::Inherit } else { m.curve };
    let open = s.curve_open;
    pane = pane.child(
        base("camera-curve", "Edit outgoing keyframe curve")
            .w_full()
            .px(10.)
            .fill(c(FAINT))
            .child(label(
                if open { "Close curve" } else { "Motion curve" },
                12.,
                550.,
                LIGHT,
            ))
            .child(spacer())
            .child(mono(format!("{} → {}", first, m.end), 11., DIM))
            .child(label(m.curve.name(), 11., 600., MINT))
            .on_press(|s: &mut State| s.curve_open = !s.curve_open),
    );
    if !open {
        return pane;
    }
    let mut grid = col().gap(4.);
    for (j, presets) in Curve::PRESETS.chunks(4).enumerate() {
        let mut line = row().gap(4.);
        for (k, &curve) in presets.iter().enumerate() {
            let on = selected == curve;
            line = line.child(
                base(&format!("curve-{}", j * 4 + k), curve.name())
                    .w((TRACK - 12.) / 4.)
                    .fill(c(if on { MINT } else { FAINT }))
                    .hover(c(if on { 0xa2ffe6 } else { LINE }))
                    .child(label(curve.name(), 11., 550., if on { INK } else { LIGHT }))
                    .on_press(move |s: &mut State| commit(s, shot, first, curve)),
            );
        }
        grid = grid.child(line);
    }
    let mut content = pane.child(grid).child(graph(m, shot, t)).child(
        row()
            .w_full()
            .center_y()
            .child(label(
                if m.curve == Curve::Hold {
                    "Cuts at the next key"
                } else if m.curve == Curve::Jump {
                    "Cuts after the first key"
                } else {
                    "Drag handles to customize"
                },
                11.,
                450.,
                DIM,
            ))
            .child(spacer())
            .child(mono(format!("{:.0}%", 100. * m.curve.sample(t)), 11., MINT)),
    );
    if let Some(i) = shot {
        content = content.child(btn("play-curve", "Play this move", move |s| {
            s.studio.preview_move(i, first, m.end)
        }));
    } else if first >= e.start && m.end < e.end {
        content = content.child(btn("play-curve", "Play this move", move |s| {
            s.preview_move(first, m.end)
        }));
    }
    content
}

/// Tiny source-progress plots in the key lane. Draw only intervals wide
/// enough to see, clipping the sampled domain before creating vertices.
pub(super) fn lane(
    mut bar: El,
    e: &Edit,
    keys: &[(usize, [f32; 4])],
    x: impl Fn(usize) -> f32,
    width: f32,
    top: f32,
    selected: Option<usize>,
) -> El {
    for pair in keys.windows(2) {
        let (a, b) = (pair[0].0, pair[1].0);
        let (start, end) = (x(a), x(b));
        let (lo, hi) = ((start + 8.).max(0.), (end - 8.).min(width));
        if hi - lo < 21. || e.subjects().any(|t| t.start < b && t.end > a) {
            continue;
        }
        let curve = e.curve_from(a);
        let active = selected.is_some_and(|f| (a..b).contains(&f));
        let color = if active {
            MINT
        } else if e.connections.contains_key(&a) {
            BLUE
        } else {
            DIM
        };
        let n = ((hi - lo) / 5.).ceil() as usize;
        let mut pts = Vec::with_capacity(n + 2);
        if curve == Curve::Jump && lo == start + 8. {
            pts.push([0., 13.]);
        }
        for i in 0..=n {
            let dx = (hi - lo) * i as f32 / n as f32;
            let t = (lo + dx - start - 8.) / (end - start - 16.);
            let v = if curve == Curve::Jump {
                1.
            } else if curve == Curve::Hold {
                0.
            } else {
                curve.sample(t)
            };
            pts.push([dx, 13. - v * 11.]);
        }
        if curve == Curve::Hold && end - 8. <= width {
            pts.push([hi - lo, 2.]);
        }
        bar = bar.child(
            canvas(
                Shape::new()
                    .stroke(pts, if active { 2. } else { 1.25 }, c(color))
                    .view_box(hi - lo, 15.),
            )
            .size(hi - lo, 15.)
            .absolute(lo, top),
        );
    }
    bar
}
