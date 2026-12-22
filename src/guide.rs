//! The editor, CLI and agent share the same offline handbook.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::sync::LazyLock;

pub struct Chapter {
    pub id: String,
    pub title: &'static str,
    pub group: &'static str,
    pub body: &'static str,
}

pub static CHAPTERS: LazyLock<Vec<Chapter>> = LazyLock::new(|| {
    let mut out = vec![];
    for (group, doc) in [
        ("Learn", include_str!("handbook.md")),
        ("Editor", include_str!("../README.md")),
        ("Agents", include_str!("../AGENT_GUIDE.md")),
    ] {
        let mut sections = doc
            .match_indices("\n##")
            .filter(|(i, _)| {
                let rest = &doc[*i + 3..];
                rest.starts_with(' ') || rest.starts_with("# ")
            })
            .map(|(i, _)| i + 1)
            .peekable();
        while let Some(start) = sections.next() {
            let end = sections.peek().copied().unwrap_or(doc.len());
            let (heading, body) = doc[start..end].split_once('\n').unwrap();
            let title = heading.trim_start_matches('#').trim();
            let id = title
                .to_ascii_lowercase()
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join("-");
            out.push(Chapter {
                id,
                title,
                body: body.trim(),
                group,
            });
        }
    }
    out
});

pub fn read(topic: Option<&str>) -> Result<Value> {
    if let Some(topic) = topic {
        let c = CHAPTERS
            .iter()
            .find(|c| c.id == topic)
            .context("Unknown guide topic. Run rosmo agent guide for the index")?;
        Ok(json!({"id":c.id,"title":c.title,"body":c.body}))
    } else {
        Ok(json!({"topics":CHAPTERS.iter().map(|c|(&c.id,c.title)).collect::<Vec<_>>()}))
    }
}

#[test]
fn all_topics_are_addressable() {
    let mut ids = std::collections::HashSet::new();
    for c in CHAPTERS.iter() {
        assert!(ids.insert(&c.id), "duplicate guide chapter {}", c.id);
        assert!(
            !read(Some(&c.id)).unwrap()["body"]
                .as_str()
                .unwrap()
                .is_empty(),
            "{}",
            c.id
        );
    }
    for id in [
        "first-edit",
        "keyboard-shortcuts",
        "edit-a-clip",
        "export",
        "build-a-sequence",
    ] {
        assert!(ids.contains(&id.to_string()));
    }
}
