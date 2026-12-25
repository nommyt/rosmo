//! Scan once when opened. Keep the detected intervals ephemeral so a
//! successful repair never leaves stale warning flags in the edit.
use super::*;
use rosmo::{
    review::{Gap, clip_gaps},
    track::Tool,
};

pub(crate) struct Queue {
    pub(super) revision: u64,
    gaps: Vec<Gap>,
    longest: bool,
    current: usize,
}

pub(in crate::ui) fn open(s: &mut State) {
    let mut gaps = if s.studio.active {
        s.studio.doc.tracking_gaps()
    } else {
        clip_gaps(&s.edit)
    };
    gaps.sort_by_key(|g| std::cmp::Reverse(g.frames()));
    let current = gaps
        .iter()
        .position(|g| {
            (g.range[0]..g.range[1]).contains(&head(s))
                && g.index.is_none_or(|i| i == s.studio.index)
        })
        .unwrap_or_default();
    s.markers.open = true;
    s.markers.review = Some(Queue {
        revision: s.studio.doc.revision,
        gaps,
        longest: true,
        current,
    });
    s.studio.history = None;
}

fn visit(s: &mut State, i: usize) {
    let Some(q) = &mut s.markers.review else {
        return;
    };
    let Some(g) = q.gaps.get(i) else { return };
    q.current = i;
    let frame = g.frame;
    if let Some(index) = g.index {
        s.studio.index = index;
        s.studio.seek(frame);
    } else {
        s.seek(frame);
    }
}

fn play(s: &mut State) {
    let Some(q) = &s.markers.review else { return };
    let i = q.current;
    let Some(&g) = q.gaps.get(i) else { return };
    visit(s, i);
    let pad = (fps(s) * 0.7).ceil() as usize;
    let cap = (fps(s) * 3.).round() as usize;
    let start = g.range[0]
        .saturating_sub(pad)
        .max(g.frame.saturating_sub(cap));
    let end = (g.range[1] + pad).min(g.frame + cap);
    if let Some(index) = g.index {
        let st = &mut s.studio;
        let c = &st.doc.clips[index];
        let span = st.doc.spans()[index];
        let at =
            |f: usize| c.source_frame(f.clamp(span.start, span.end - 1) - span.start, st.doc.fps);
        st.preview_move(index, at(start), at(end - 1));
    } else {
        s.preview_move(start.max(s.edit.start), end.min(s.edit.end) - 1);
    }
}

fn correct(s: &mut State, g: Gap, recover: bool) {
    if !(g.range[0]..g.range[1]).contains(&head(s)) {
        let Some(q) = &s.markers.review else { return };
        visit(s, q.current);
    }
    let hz = g
        .index
        .map_or_else(|| fps(s), |i| s.studio.doc.clips[i].fps);
    let radius = (s.repair_quarters as f64 * hz / 4.).round().max(1.) as usize;
    s.markers = Panel::default();
    s.fx_open = false;
    s.curve_open = false;
    s.tab = 0;
    s.studio.tab = 3;
    repair::arm(
        s,
        g.index,
        if recover {
            Tool::Recover
        } else {
            Tool::Pin(radius)
        },
    );
}

pub(super) fn inspector(s: &State, q: &Queue, h: f32) -> El {
    let mut panel = col()
        .key("tracking-queue")
        .w(RIGHT)
        .h(h - 57.)
        .px(PAD)
        .py(12.)
        .gap(10.)
        .scroll(ScrollSpec::default());
    let hz = fps(s);
    let n = q.gaps.len();
    panel = panel.child(heading(&format!("Estimated intervals   ·   {n}")));
    if let Some(&g) = q.gaps.get(q.current) {
        let i = q.current;
        let longest = q.longest;
        let count = n.div_ceil(10);
        panel = panel
            .child(segment(
                "gap-order",
                ["Longest", "Time"],
                (!longest) as u8,
                |s, v| {
                    if let Some(q) = &mut s.markers.review {
                        q.longest = v == 0;
                        q.gaps.sort_by_key(|g| {
                            (
                                if q.longest {
                                    usize::MAX - g.frames()
                                } else {
                                    0
                                },
                                g.range[0],
                            )
                        });
                        visit(s, 0);
                    }
                },
            ))
            .child(sequence::step(
                "Interval",
                format!("{} / {n}", i + 1),
                move |s, d| visit(s, i.saturating_add_signed(d as isize).min(n - 1)),
            ))
            .child(mono(
                format!(
                    "{}   –   {}",
                    timestamp(g.range[0], hz),
                    timestamp(g.range[1] - 1, hz)
                ),
                12.,
                repair::AMBER,
            ))
            .child(label(
                format!("Source  {} – {}", g.source[0], g.source[1] - 1),
                12.,
                500.,
                DIM,
            ))
            .child(
                row()
                    .gap(7.)
                    .child(btn("gap-jump", "Go to center", move |s| visit(s, i)))
                    .child(btn("gap-play", "Play context", play)),
            )
            .child(label(
                "Seek to a clear frame, then draw a box.",
                11.,
                500.,
                DIM,
            ))
            .child(
                row()
                    .gap(7.)
                    .child(btn("gap-correct", "Correct position", move |s| {
                        correct(s, g, false)
                    }))
                    .child(btn("gap-recover", "Reacquire", move |s| {
                        correct(s, g, true)
                    })),
            )
            .child(line());
        if count > 1 {
            panel = panel.child(sequence::step(
                "Page",
                format!("{} / {count}", i / 10 + 1),
                move |s, d| {
                    visit(
                        s,
                        (i / 10).saturating_add_signed(d as isize).min(count - 1) * 10,
                    )
                },
            ));
        }
        for (j, m) in q.gaps.iter().enumerate().skip(i / 10 * 10).take(10) {
            let shot = m
                .index
                .map_or(String::new(), |k| format!("Shot {}   ·   ", k + 1));
            let name = format!("{}Subject {}", shot, m.subject + 1);
            panel = panel.child(
                base(&format!("gap-row-{j}"), &name)
                    .size(TRACK, 46.)
                    .px(10.)
                    .fill(c(if j == i { LINE } else { FAINT }))
                    .child(
                        col()
                            .gap(2.)
                            .grow(1.)
                            .child(label(name, 12., 550., LIGHT))
                            .child(mono(timestamp(m.range[0], hz), 11., DIM)),
                    )
                    .child(mono(
                        format!("{:.2} s", m.frames() as f64 / hz),
                        12.,
                        repair::AMBER,
                    ))
                    .on_press(move |s: &mut State| visit(s, j)),
            );
        }
    } else {
        panel = panel.child(label("No estimates in this trim.", 12., 500., DIM));
    }
    col()
        .size(RIGHT, h)
        .fill(c(PANEL))
        .child(
            row()
                .w_full()
                .h(56.)
                .px(PAD)
                .center_y()
                .gap(6.)
                .child(btn("gap-back", "‹", |s| s.markers.review = None))
                .child(label("Tracking gaps", 14., 650., LIGHT))
                .child(spacer())
                .child(btn("gap-close", "Done", toggle)),
        )
        .child(line())
        .child(panel)
}
