//! Bounded local undo for revisioned documents. The document rename is the
//! commit point: interrupted writes leave the old revision's index usable.
use crate::{
    project::{self, Project},
    sequence::Timeline,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub trait Document: Serialize + DeserializeOwned {
    fn revision(&self) -> u64;
    fn advance(&mut self, rev: u64);
    fn check(&self) -> Result<()>;
}
impl Document for Timeline {
    fn revision(&self) -> u64 {
        self.revision
    }
    fn advance(&mut self, rev: u64) {
        self.revision = rev;
    }
    fn check(&self) -> Result<()> {
        self.validate()
    }
}
impl Document for Project {
    fn revision(&self) -> u64 {
        self.revision
    }
    fn advance(&mut self, rev: u64) {
        self.revision = rev;
    }
    fn check(&self) -> Result<()> {
        ensure!(
            self.version == 1 && self.source.is_absolute(),
            "Invalid project"
        );
        self.edit.validate(self.frames)
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Entry {
    pub revision: u64,
    pub action: String,
    pub time: u64,
    bytes: usize,
    #[serde(rename = "sha256")]
    digest: String,
}
#[derive(Serialize, Deserialize, Default)]
pub struct Log {
    head: String,
    pub undo: Vec<Entry>,
    pub redo: Vec<Entry>,
}
impl Log {
    pub fn summary(&self, revision: u64) -> serde_json::Value {
        let rows = |stack: &[Entry]| {
            stack
                .iter()
                .rev()
                .map(|v| serde_json::json!([v.revision, v.action, v.time]))
                .collect::<Vec<_>>()
        };
        serde_json::json!({"revision":revision,"columns":["snapshot","action","unix_seconds"],"undo":rows(&self.undo),"redo":rows(&self.redo)})
    }
}
pub enum Action<'a> {
    Edit(&'a str),
    Merge(&'a str),
    Undo,
    Redo,
}
fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn dir(path: &Path) -> Result<PathBuf> {
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().context("Missing document name")?);
    name.push(".history");
    let dir = path.with_file_name(name);
    ensure!(!dir.is_symlink(), "Invalid history directory");
    Ok(dir)
}
fn load(dir: &Path, rev: u64, head: String) -> Result<Log> {
    let index = dir.join(format!("index-{rev}.json"));
    if index.try_exists()? {
        let log: Log = project::read(&index)?;
        if log.head == head {
            return Ok(log);
        }
    }
    // A copied or externally replaced document starts a new history.
    Ok(Log {
        head,
        ..Default::default()
    })
}
fn bytes(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        !path.is_symlink() && fs::metadata(path)?.len() < 128_000_000,
        "Invalid or oversized document"
    );
    Ok(fs::read(path)?)
}
pub fn inspect(path: &Path, revision: u64) -> Result<Log> {
    if !path.try_exists()? {
        return Ok(Log::default());
    }
    load(&dir(path)?, revision, digest(&bytes(path)?))
}
fn write(path: &Path, data: &[u8]) -> Result<()> {
    ensure!(data.len() < 128_000_000, "Document too large");
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut out = tempfile::NamedTempFile::new_in(parent)?;
    out.write_all(data)?;
    out.persist(path)?;
    Ok(())
}
/// Caller holds the document lock. Never reuse a historical revision as
/// the current revision: stale agent patches must fail even after undo.
pub fn commit<T: Document>(
    path: &Path,
    doc: &mut T,
    empty: Option<&T>,
    action: Action<'_>,
) -> Result<()> {
    #[derive(Deserialize)]
    struct Stamp {
        revision: u64,
    }
    let rev = doc.revision();
    let next = rev.checked_add(1).context("Revision overflow")?;
    let old = if path.try_exists()? {
        bytes(path)?
    } else {
        serde_json::to_vec(empty.context("Missing document")?)?
    };
    ensure!(
        serde_json::from_slice::<Stamp>(&old)?.revision == rev,
        "Revision changed on disk. Reload before editing"
    );
    let dir = dir(path)?;
    let mut log = load(&dir, rev, digest(&old))?;
    let snapshot = |r| dir.join(format!("snapshot-{r}.json"));
    let entry = |label: &str| Entry {
        revision: rev,
        action: label.chars().take(100).collect(),
        time: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        bytes: old.len(),
        digest: log.head.clone(),
    };
    let mut expired = vec![];
    let mut save_old = true;
    match action {
        Action::Edit(label) | Action::Merge(label) => {
            expired.append(&mut log.redo);
            if matches!(action, Action::Merge(_)) && !log.undo.is_empty() {
                save_old = false;
            } else {
                log.undo.push(entry(label));
            }
        }
        Action::Undo | Action::Redo => {
            let (from, to) = if matches!(action, Action::Undo) {
                (&mut log.undo, &mut log.redo)
            } else {
                (&mut log.redo, &mut log.undo)
            };
            let target = from.pop().context("No more changes in this direction")?;
            let data = bytes(&snapshot(target.revision))?;
            ensure!(digest(&data) == target.digest, "History snapshot changed");
            *doc = serde_json::from_slice(&data)?;
            to.push(entry(&target.action));
            expired.push(target);
        }
    }
    doc.advance(next);
    doc.check()?;
    let new = serde_json::to_vec(doc)?;
    log.head = digest(&new);
    // Drop only our retired snapshots. Never delete arbitrary directory contents.
    let mut size = log
        .undo
        .iter()
        .chain(&log.redo)
        .map(|v| v.bytes as u128)
        .sum::<u128>();
    while log.undo.len() + log.redo.len() > 50 || size > 256 * 1024 * 1024 {
        let list = if log.undo.len() >= log.redo.len() {
            &mut log.undo
        } else {
            &mut log.redo
        };
        let v = list.remove(0);
        size -= v.bytes as u128;
        expired.push(v);
    }
    fs::create_dir_all(&dir)?;
    if save_old {
        write(&snapshot(rev), &old)?;
    }
    project::write(&dir.join(format!("index-{next}.json")), &log, true)?;
    write(path, &new)?;
    let _ = fs::remove_file(dir.join(format!("index-{rev}.json")));
    for v in expired {
        let _ = fs::remove_file(snapshot(v.revision));
    }
    Ok(())
}

/// Show what the next undo or redo would change, without streaming track
/// samples or media paths from unrelated shots into an agent conversation.
pub fn diff(path: &Path, revision: u64, redo: bool) -> Result<serde_json::Value> {
    use serde_json::{Value, json};
    let data = bytes(path)?;
    let dir = dir(path)?;
    let log = load(&dir, revision, digest(&data))?;
    let entry = if redo {
        log.redo.last()
    } else {
        log.undo.last()
    }
    .context("No changes in this direction")?;
    let other = bytes(&dir.join(format!("snapshot-{}.json", entry.revision)))?;
    ensure!(digest(&other) == entry.digest, "History snapshot changed");
    let current: Value = serde_json::from_slice(&data)?;
    let target: Value = serde_json::from_slice(&other)?;
    fn small(v: &Value) -> Value {
        match v {
            Value::Array(a) => json!({"items":a.len()}),
            Value::Object(m) => json!({"fields":m.len()}),
            Value::String(s) if s.len() > 150 => {
                json!(format!("{}…", s.chars().take(100).collect::<String>()))
            }
            _ => v.clone(),
        }
    }
    fn walk(key: &str, a: &Value, b: &Value, rows: &mut Vec<Value>) {
        if rows.len() > 32 || key == "/revision" || a == b {
            return;
        }
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                for k in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                    let k2 = k.replace('~', "~0").replace('/', "~1");
                    walk(&format!("{key}/{k2}"), &a[k], &b[k], rows);
                    if rows.len() > 32 {
                        break;
                    }
                }
            }
            (Value::Array(x), Value::Array(y))
                if x.len() == y.len() && (key == "/clips" || x.len() <= 32) =>
            {
                for (i, (p, q)) in x.iter().zip(y).enumerate() {
                    walk(&format!("{key}/{i}"), p, q, rows);
                    if rows.len() > 32 {
                        break;
                    }
                }
            }
            (Value::Array(x), Value::Array(y)) => {
                let first = x.iter().zip(y).take_while(|(p, q)| p == q).count();
                rows.push(json!([key, small(a), small(b), first]))
            }
            _ => rows.push(json!([key, small(a), small(b)])),
        }
    }
    let mut rows = vec![];
    walk("", &current, &target, &mut rows);
    let truncated = rows.len() > 32;
    rows.truncate(32);
    Ok(
        json!({"revision":revision,"action":entry.action,"snapshot":entry.revision,"direction":if redo {"redo"}else{"undo"},
        "columns":["pointer","current","target","first_changed_index_if_summarized"],"changes":rows,"truncated":truncated}),
    )
}
