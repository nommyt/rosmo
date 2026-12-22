use super::*;
use rosmo::guide::*;
pub struct Guide {
    pub page: usize,
    pub query: rune::TextEdit,
}
pub fn open(s: &mut State, page: usize) {
    s.pause();
    s.studio.stop();
    s.menu = None;
    s.guide = Some(Guide {
        page,
        query: rune::TextEdit::new(""),
    });
}
fn paragraph(body: &str, width: f32) -> El {
    let mut out = col().w(width).gap(11.);
    let mut code = false;
    for l in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if l.starts_with("```") {
            code = !code;
            continue;
        }
        if l.starts_with("|---") {
            continue;
        }
        let cleaned = l.replace("**", "").replace('`', "");
        let row_width = (width * 0.35).min(230.);
        let part =
            if let Some((key, desc)) = cleaned.strip_prefix('|').and_then(|l| l.split_once('|')) {
                row()
                    .w(width)
                    .gap(16.)
                    .child(label(key.trim(), 13., 600., MINT).w(row_width).wrap())
                    .child(
                        label(
                            desc.trim_end_matches('|').trim().replace('|', "   ·   "),
                            14.,
                            450.,
                            LIGHT,
                        )
                        .w(width - row_width - 16.)
                        .wrap(),
                    )
            } else if code {
                mono(l, 12., MINT).w(width).wrap()
            } else if l.starts_with("**") && l.ends_with("**") {
                label(cleaned, 16., 640., MINT).w(width).wrap()
            } else {
                label(cleaned, 15., 440., LIGHT).w(width).wrap()
            };
        out = out.child(part);
    }
    out
}
pub fn view(g: &Guide, w: f32, h: f32) -> El {
    let query = g.query.text.trim().to_lowercase();
    let results: Vec<_> = CHAPTERS
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            query.is_empty()
                || c.title.to_lowercase().contains(&query)
                || c.body.to_lowercase().contains(&query)
        })
        .collect();
    let selected = results
        .iter()
        .find(|(i, _)| *i == g.page)
        .or_else(|| results.first())
        .copied();
    let mut list = col()
        .key(format!("contents-{query}"))
        .scroll(ScrollSpec::default())
        .size(300., h - 153.)
        .px(15.)
        .gap(4.);
    let mut group = "";
    for (i, cpt) in &results {
        let i = *i;
        if group != cpt.group {
            group = cpt.group;
            list = list.child(row().h(37.).center_y().px(9.).child(label(
                group.to_ascii_uppercase(),
                11.,
                700.,
                DIM,
            )));
        }
        let active = selected.is_some_and(|(k, _)| k == i);
        list = list.child(
            base(&format!("help-{}", cpt.id), cpt.title)
                .w(270.)
                .h(34.)
                .px(10.)
                .fill(c(if active { 0x234841 } else { PANEL }))
                .child(label(
                    abbreviated(cpt.title, 36),
                    13.,
                    520.,
                    if active { MINT } else { LIGHT },
                ))
                .child(spacer())
                .on_press(move |s: &mut State| {
                    if let Some(g) = &mut s.guide {
                        g.page = i;
                    }
                }),
        );
    }
    let aside = col()
        .size(300., h - 65.)
        .fill(c(PANEL))
        .gap(12.)
        .child(
            row().w(300.).px(16.).h(60.).center_y().child(
                rune::text_input(&g.query, TextStyle::new(14., 450.))
                    .single_line()
                    .key("guide-search")
                    .w(268.)
                    .h(38.)
                    .px(12.)
                    .align_y(rune::Align::Center)
                    .radius(7.)
                    .fill(c(BG))
                    .border(1., c(LINE))
                    .placeholder("Search the guide", c(DIM))
                    .color(c(LIGHT))
                    .on_edit(|s: &mut State| &mut s.guide.as_mut().unwrap().query),
            ),
        )
        .child(list);
    let width = (w - 396.).min(880.);
    let main = if let Some((i, chapter)) = selected {
        let mut nav = row().w(width).h(70.).center_y().gap(10.);
        let pos = results.iter().position(|(j, _)| *j == i).unwrap();
        for (name, idx) in [("Previous", pos.checked_sub(1)), ("Next", Some(pos + 1))] {
            if let Some(&(j, _)) = idx.and_then(|p| results.get(p)) {
                nav = nav.child(btn(&format!("guide-{name}"), name, move |s| {
                    if let Some(g) = &mut s.guide {
                        g.page = j;
                    }
                }));
            }
        }
        col()
            .key(format!("article-{i}"))
            .scroll(ScrollSpec::default())
            .size(w - 300., h - 65.)
            .px((w - 300. - width) * 0.5)
            .py(32.)
            .gap(18.)
            .child(label(
                format!("{}   /   {:02}", chapter.group, i + 1),
                12.,
                650.,
                MINT,
            ))
            .child(label(chapter.title, 26., 670., LIGHT).w(width).wrap())
            .child(line())
            .child(paragraph(chapter.body, width))
            .child(nav)
    } else {
        col()
            .size(w - 300., h - 65.)
            .center()
            .child(heading("No matching chapters"))
            .child(label("Try a shorter search.", 14., 450., DIM))
    };
    col()
        .size(w, h)
        .fill(c(BG))
        .child(
            row()
                .w(w)
                .h(64.)
                .fill(c(PANEL))
                .px(22.)
                .center_y()
                .gap(14.)
                .child(icon(&LOGO, 27.).color(c(MINT)))
                .child(label("Rosmo Guide", 19., 650., LIGHT))
                .child(mono(env!("CARGO_PKG_VERSION"), 11., DIM))
                .child(spacer())
                .child(btn("guide-shortcuts", "Keyboard shortcuts", |s| open(s, 1)))
                .child(btn("guide-close", "Close   Esc", |s| s.guide = None)),
        )
        .child(line())
        .child(row().child(aside).child(main))
}
