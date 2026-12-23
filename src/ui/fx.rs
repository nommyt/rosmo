//! One inspector for the clip and sequence editors. Keep all effect
//! boundaries in original source frames, even under a speed curve.
use super::*;
use rosmo::effects::{Effect, Kind, Shape};
use rosmo::sequence::Change;

pub(super) const GOLD: u32 = 0xffc381;
#[derive(Clone, Copy)]
struct Scope {
    index: Option<usize>,
    start: usize,
    end: usize,
    frame: usize,
    fps: f64,
}
impl Scope {
    fn current(s: &State) -> Option<Self> {
        if s.studio.active {
            let st = &s.studio;
            let (i, frame) = st.doc.locate(st.frame, st.index)?;
            let c = &st.doc.clips[i];
            Some(Self {
                index: Some(i),
                start: c.start,
                end: c.end,
                frame,
                fps: c.fps,
            })
        } else {
            Some(Self {
                index: None,
                start: s.edit.start,
                end: s.edit.end,
                frame: s.frame,
                fps: s.fps() as f64,
            })
        }
    }
    fn edit(self, s: &State) -> &Edit {
        match self.index {
            Some(i) => &s.studio.doc.clips[i].edit,
            None => &s.edit,
        }
    }
    fn jump(self, s: &mut State, f: usize) {
        let f = f.clamp(self.start, self.end - 1);
        if let Some(i) = self.index {
            let st = &mut s.studio;
            let t = &st.doc;
            let out = t.spans()[i].start + t.clips[i].local_frame(f, t.fps);
            st.index = i;
            st.seek(out);
        } else {
            s.seek(f)
        }
    }
    fn message(self, s: &mut State, text: &str) {
        if self.index.is_some() {
            s.studio.message = text.into()
        } else {
            s.status = text.into()
        }
    }
    fn commit(self, s: &mut State, old: Option<Effect>, fx: Option<Effect>) {
        if old == fx {
            return;
        }
        let replace = old.map(|v| v.start);
        if let Some(i) = self.index {
            s.studio.change(Change::CameraEffect {
                index: i,
                replace,
                effect: fx,
            });
        } else {
            let mut e = s.edit.clone();
            if let Err(err) = e.change_effect(s.frames(), replace, fx) {
                s.status = err.to_string();
                return;
            }
            s.change(|edit| *edit = e);
            s.status = if fx.is_some() {
                "Camera effect applied"
            } else {
                "Camera effect removed"
            }
            .into();
        }
    }
    fn choose(self, s: &mut State, kind: Kind) {
        if !(self.start..self.end).contains(&self.frame) {
            self.message(s, "Seek inside the trim to add an effect");
            return;
        }
        let edit = self.edit(s);
        if let Some(old) = edit.effect_at(self.frame) {
            self.commit(s, Some(old), Some(Effect { kind, ..old }));
            return;
        }
        let (lo, hi) = limits(&edit.effects, self.frame, self.start, self.end);
        if hi - lo < 3 {
            self.message(s, "Leave at least three frames between effects");
            return;
        }
        let len = ((3. * self.fps).round() as usize).clamp(3, hi - lo);
        let start = self.frame.saturating_sub(len / 2).clamp(lo, hi - len);
        let fx = Effect {
            kind,
            start,
            end: start + len,
            strength: 100.,
            shape: Shape::Pulse,
        };
        self.commit(s, None, Some(fx));
        if s.playing.is_none() && s.studio.playing.is_none() {
            self.jump(s, start + len / 2);
        }
    }
}
fn limits(effects: &[Effect], frame: usize, start: usize, end: usize) -> (usize, usize) {
    let lo = effects
        .iter()
        .rev()
        .find(|e| e.end <= frame)
        .map_or(start, |e| e.end.max(start));
    let hi = effects
        .iter()
        .find(|e| e.start > frame)
        .map_or(end, |e| e.start.min(end));
    (lo, hi)
}
pub(super) fn button(count: usize) -> El {
    let name = if count > 0 {
        format!("Camera effects    ·    {count}")
    } else {
        "Camera effects".into()
    };
    btn("camera-effects", &name, |s| s.fx_open = true).w(TRACK)
}
fn seek_fx(s: &mut State, ctx: Scope, fx: Effect, play: bool) {
    let lo = fx.start.max(ctx.start);
    let hi = fx.end.min(ctx.end);
    if lo >= hi {
        return;
    }
    ctx.jump(s, if play { lo } else { lo + (hi - lo) / 2 });
    if play {
        if ctx.index.is_some() {
            s.studio.toggle()
        } else {
            s.toggle()
        }
    }
}

pub(super) fn panel(s: &State) -> El {
    let mut p = col().gap(9.).child(
        row()
            .center_y()
            .child(heading("Camera effects"))
            .child(spacer())
            .child(btn("effects-close", "Done", |s| s.fx_open = false)),
    );
    let Some(ctx) = Scope::current(s) else {
        return p;
    };
    let edit = ctx.edit(s);
    let active = edit
        .effect_at(ctx.frame)
        .filter(|_| (ctx.start..ctx.end).contains(&ctx.frame));
    let mut rail = el()
        .size(TRACK, 26.)
        .radius(5.)
        .fill(c(BG))
        .cursor(Cursor::Pointer);
    let x = |f: usize| {
        TRACK * (f.clamp(ctx.start, ctx.end) - ctx.start) as f32 / (ctx.end - ctx.start) as f32
    };
    for &fx in &edit.effects {
        let w = x(fx.end) - x(fx.start);
        if w > 0. {
            rail = rail.child(
                el().size(w.max(1.), 20.)
                    .absolute(x(fx.start), 3.)
                    .radius(4.)
                    .fill(c(if fx.contains(ctx.frame) {
                        GOLD
                    } else {
                        0x986039
                    })),
            );
        }
    }
    rail = rail
        .child(
            el().size(2., 26.)
                .absolute(x(ctx.frame).min(TRACK - 2.), 0.)
                .fill(c(LIGHT)),
        )
        .on_drag(move |s: &mut State, d: &mut Drag, _| {
            let f = ctx.start + ((d.x / d.w).clamp(0., 1.) * (ctx.end - ctx.start) as f32) as usize;
            ctx.jump(s, f);
        });
    p = p.child(rail);
    p = p.child(label("Hover to preview  ·  Click to apply", 12., 500., DIM));
    for pair in Kind::GRID {
        let mut r = row().gap(6.);
        for (name, kind) in pair {
            let on = active.is_some_and(|v| v.kind == kind);
            r = r.child(
                base(&format!("fx-{name}"), name)
                    .w((TRACK - 6.) / 2.)
                    .fill(c(if on { 0x58412c } else { FAINT }))
                    .hover(c(LINE))
                    .child(label(name, 12., 550., if on { GOLD } else { LIGHT }))
                    .on_hover_change(move |s: &mut State, inside, _| s.hover_effect(kind, inside))
                    .on_press(move |s: &mut State| {
                        s.hover_effect(kind, false);
                        ctx.choose(s, kind)
                    }),
            );
        }
        p = p.child(r);
    }
    if let Some(fx) = active {
        let (lo, hi) = limits(
            &edit.effects,
            ctx.frame,
            ctx.start.min(fx.start),
            ctx.end.max(fx.end),
        );
        p = p.child(
            row()
                .center_y()
                .child(label(fx.kind.name(), 13., 650., GOLD))
                .child(spacer())
                .child(mono(
                    format!("{:.2} s source", (fx.end - fx.start) as f64 / ctx.fps),
                    11.,
                    DIM,
                )),
        );
        let mut opts = row().gap(4.);
        for (name, shape) in ["Pulse", "In", "Out", "Hold"].into_iter().zip(Shape::ALL) {
            let on = fx.shape == shape;
            opts = opts.child(
                base(&format!("fx-shape-{name}"), name)
                    .w((TRACK - 12.) / 4.)
                    .fill(c(if on { 0x58412c } else { FAINT }))
                    .child(label(name, 12., 550., if on { GOLD } else { LIGHT }))
                    .on_press(move |s: &mut State| {
                        ctx.commit(s, Some(fx), Some(Effect { shape, ..fx }))
                    }),
            );
        }
        p = p
            .child(opts)
            .child(sequence::step(
                "Strength",
                format!("{:.0}%", fx.strength),
                move |s, d| {
                    let strength = (fx.strength + 5. * d as f32).clamp(0., 100.);
                    ctx.commit(s, Some(fx), Some(Effect { strength, ..fx }))
                },
            ))
            .child(sequence::step(
                "In frame",
                fx.start.to_string(),
                move |s, d| {
                    let start = fx
                        .start
                        .saturating_add_signed(d as isize)
                        .clamp(lo, fx.end - 3);
                    ctx.commit(s, Some(fx), Some(Effect { start, ..fx }))
                },
            ))
            .child(sequence::step(
                "Out frame",
                (fx.end - 1).to_string(),
                move |s, d| {
                    let end = fx
                        .end
                        .saturating_add_signed(d as isize)
                        .clamp(fx.start + 3, hi);
                    ctx.commit(s, Some(fx), Some(Effect { end, ..fx }))
                },
            ))
            .child(
                row()
                    .gap(5.)
                    .child(btn("fx-in", "Set in", move |s| {
                        ctx.commit(
                            s,
                            Some(fx),
                            Some(Effect {
                                start: ctx.frame,
                                ..fx
                            }),
                        )
                    }))
                    .child(btn("fx-out", "Set out", move |s| {
                        ctx.commit(
                            s,
                            Some(fx),
                            Some(Effect {
                                end: ctx.frame + 1,
                                ..fx
                            }),
                        )
                    }))
                    .child(btn("fx-watch", "Play", move |s| seek_fx(s, ctx, fx, true)))
                    .child(btn("fx-delete", "Remove", move |s| {
                        ctx.commit(s, Some(fx), None)
                    })),
            );
    }
    p = p.child(label(
        "Click the strip to seek within the shot.",
        12.,
        450.,
        DIM,
    ));
    for &fx in edit
        .effects
        .iter()
        .filter(|e| e.end > ctx.start && e.start < ctx.end)
    {
        let name = format!("{}   ·   {}–{}", fx.kind.name(), fx.start, fx.end - 1);
        p = p.child(
            btn(&format!("fx-jump-{}", fx.start), &name, move |s| {
                seek_fx(s, ctx, fx, false)
            })
            .w(TRACK),
        );
    }
    p
}

// Use the same discrete sample boundaries for drawing and hit testing.
// The timeline may repeat a slow source frame or skip a very short effect.
fn blocks(s: &State, width: f32, mut visit: impl FnMut(usize, Effect, f32, f32)) {
    let st = &s.studio;
    let t = &st.doc;
    let span = st.span();
    let at = |f: usize| (f as f32 - st.left as f32) * width / span as f32;
    for (i, (part, range)) in t.clips.iter().zip(t.spans()).enumerate() {
        if range.start >= st.left + span || range.end <= st.left {
            continue;
        }
        for &fx in &part.edit.effects {
            if fx.start >= part.end || fx.end <= part.start {
                continue;
            }
            if let Some(r) = part.output_range(fx.start..fx.end, t.fps) {
                let l = at(range.start + r.start);
                let h = at(range.start + r.end);
                if h > 0. && l < width {
                    visit(i, fx, l, h);
                }
            }
        }
    }
}
pub(super) fn extra(s: &State) -> f32 {
    if s.studio.doc.output.format != 3
        && s.studio.doc.clips.iter().any(|p| {
            p.edit
                .effects
                .iter()
                .any(|e| e.start < p.end && e.end > p.start)
        })
    {
        24.
    } else {
        0.
    }
}
pub(super) fn lane(s: &State, width: f32) -> El {
    let mut bar = el()
        .size(width, 22.)
        .absolute(0., 103.)
        .radius(4.)
        .fill(c(0x30271e));
    let active = s.studio.doc.locate(s.studio.frame, s.studio.index);
    let mut tiles = Vec::new();
    blocks(s, width, |i, fx, l, h| {
        let x = l.max(0.);
        let w = (h.min(width) - x).max(1.);
        let on = active.is_some_and(|(j, f)| j == i && fx.contains(f));
        let mut tile = el().size(w, 20.).absolute(x, 1.).radius(4.).fill(c(if on {
            0x87542c
        } else {
            0x593b26
        }));
        if w > 100. {
            tile = tile.child(label(fx.kind.name(), 11., 570., LIGHT).absolute(10., 3.));
        }
        if w > 14. {
            for pos in [l - x + 2., h - x - 5.] {
                if pos >= 0. && pos + 3. <= w {
                    tile = tile.child(
                        el().size(3., 14.)
                            .absolute(pos, 3.)
                            .radius(1.)
                            .fill(c(GOLD)),
                    );
                }
            }
        }
        tiles.push(tile);
    });
    for tile in tiles {
        bar = bar.child(tile);
    }
    bar
}
pub(super) fn drag(s: &mut State, d: &mut Drag) {
    if d.phase == Phase::Down {
        let mut hit = None;
        blocks(s, d.w, |i, fx, l, h| {
            if (l..h).contains(&d.x) {
                let margin = ((h - l) * 0.25).min(10.);
                hit = Some((
                    i,
                    fx,
                    if d.x - l < margin {
                        10.
                    } else if h - d.x < margin {
                        11.
                    } else {
                        12.
                    },
                ));
            }
        });
        s.studio.stop();
        s.studio.tab = 3;
        s.fx_open = true;
        if let Some((i, fx, mode)) = hit {
            s.studio.index = i;
            d.data = mode;
            d.data_xy = [(fx.start >> 16) as f32, (fx.start & 65535) as f32];
        } else {
            d.data = 13.;
        }
    }
    let st = &mut s.studio;
    let frame = |x: f32| st.left + ((x / d.w).clamp(0., 1.) * st.span() as f32) as usize;
    let target = frame(d.x);
    if d.data == 13. {
        st.seek(target);
        return;
    }
    let i = st.index;
    let Some(c) = st.doc.clips.get(i) else { return };
    let start = ((d.data_xy[0] as usize) << 16) | d.data_xy[1] as usize;
    let Some(old) = c.edit.effect_at(start).filter(|e| e.start == start) else {
        return;
    };
    let p = st.doc.spans()[i];
    let src = |f: usize| c.source_frame(f.clamp(p.start, p.end - 1) - p.start, st.doc.fps);
    let (lo, hi) = limits(
        &c.edit.effects,
        old.start,
        c.start.min(old.start),
        c.end.max(old.end),
    );
    let mut fx = old;
    match d.data as u8 {
        10 => fx.start = src(target).clamp(lo, old.end - 3),
        11 => fx.end = (src(target.saturating_sub(1)) + 1).clamp(old.start + 3, hi),
        _ => {
            let len = old.end - old.start;
            let offset = src(frame(d.x - d.dx)).saturating_sub(old.start);
            fx.start = src(target).saturating_sub(offset).clamp(lo, hi - len);
            fx.end = fx.start + len;
        }
    }
    match d.phase {
        Phase::Move => {
            st.ghost = Some((
                d.window[0],
                format!("{}   {}–{}", fx.kind.name(), fx.start, fx.end - 1),
            ))
        }
        Phase::Up => {
            st.ghost = None;
            if d.dx.abs() < 3. {
                st.seek(target.clamp(p.start, p.end - 1));
                return;
            }
            if fx != old {
                let Some(range) = c.output_range(fx.start..fx.end, st.doc.fps) else {
                    st.message = "Effect falls between displayed frames".into();
                    return;
                };
                let f = p.start + (range.start + range.end) / 2;
                st.change(Change::CameraEffect {
                    index: i,
                    replace: Some(old.start),
                    effect: Some(fx),
                });
                st.seek(f);
            }
        }
        _ => {}
    }
}
