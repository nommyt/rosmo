//! A directory owns its exports and cuts. Local footage is discovered on open,
//! so neither copied originals nor absolute paths to these files are required.
use crate::{extensions, project};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Recent {
    pub root: PathBuf,
    pub count: usize,
}
#[derive(Debug)]
pub struct Folder {
    pub root: PathBuf,
    pub videos: Vec<PathBuf>,
}
pub fn documents() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("HOME").context("Missing home directory")?)
            .join("Documents/Rosmo"),
    )
}
fn video(p: &Path) -> bool {
    p.extension().is_some_and(|s| {
        ["osv", "mp4", "mov"]
            .iter()
            .any(|ext| s.eq_ignore_ascii_case(ext))
    })
}
fn exported(p: &Path) -> bool {
    if !p
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
    {
        return false;
    }
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    stem.ends_with("-rosmo")
        || stem
            .rsplit_once("-rosmo-")
            .is_some_and(|(_, n)| n.parse::<usize>().is_ok())
}
fn index() -> PathBuf {
    extensions::data_dir().join("projects.json")
}
pub fn recent() -> Vec<Recent> {
    project::read(&index()).unwrap_or_default()
}
pub fn forget(root: &Path) -> Result<()> {
    let mut rows = recent();
    rows.retain(|r| r.root != root);
    project::write(&index(), &rows, true)
}
impl Folder {
    pub fn create(parent: &Path, name: &str) -> Result<Self> {
        let name = name.trim();
        ensure!(
            matches!(
                Path::new(name).components().next(),
                Some(Component::Normal(_))
            ) && !name.contains(['/', '\\'])
                && !name.starts_with('.')
                && !name.chars().any(char::is_control),
            "Choose a project name without paths or control characters"
        );
        fs::create_dir_all(parent)?;
        let root = parent.join(name);
        fs::create_dir(&root)
            .with_context(|| format!("Cannot create {}. Choose a unique name", root.display()))?;
        Self::open(&root, &[])
    }
    pub fn open(root: &Path, add: &[PathBuf]) -> Result<Self> {
        let root = root.canonicalize()?;
        ensure!(root.is_dir(), "Project directory unavailable");
        let meta = root.join(".rosmo");
        ensure!(!meta.is_symlink(), "Project metadata must be local");
        let links_path = meta.join("links.json");
        let mut videos = vec![];
        let mut seen = HashSet::new();
        for file in fs::read_dir(&root)? {
            let p = file?.path();
            if p.file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
            {
                continue;
            }
            if video(&p) && !exported(&p) && p.is_file() {
                let p = p.canonicalize()?;
                if seen.insert(p.clone()) {
                    videos.push(p)
                }
            }
        }
        let mut links: Vec<PathBuf> = if links_path.try_exists()? {
            project::read(&links_path)?
        } else {
            vec![]
        };
        for path in &links {
            ensure!(path.is_absolute() && video(path), "Invalid media link");
            if seen.insert(path.clone()) {
                videos.push(path.clone());
            }
        }
        if !add.is_empty() {
            let old = links.len();
            for file in add {
                ensure!(
                    file.is_file() && video(file),
                    "Choose OSV, MP4 or MOV footage"
                );
                let path = file.canonicalize()?;
                if seen.insert(path.clone()) {
                    links.push(path.clone());
                    videos.push(path);
                }
            }
            if links.len() != old {
                fs::create_dir_all(&meta)?;
                project::write(&links_path, &links, true)?;
            }
        }
        videos.sort_by(|a, b| b.file_name().cmp(&a.file_name()).then_with(|| a.cmp(b)));
        Ok(Self { root, videos })
    }
    pub fn remember(&self) -> Result<Vec<Recent>> {
        let mut rows = recent();
        rows.retain(|r| r.root != self.root);
        rows.insert(
            0,
            Recent {
                root: self.root.clone(),
                count: self.videos.len(),
            },
        );
        rows.truncate(32);
        fs::create_dir_all(extensions::data_dir())?;
        project::write(&index(), &rows, true)?;
        Ok(rows)
    }
    pub fn edit_path(root: &Path, source: &Path) -> PathBuf {
        let key = source.strip_prefix(root).unwrap_or(source);
        let hash = Sha256::digest(key.as_os_str().as_encoded_bytes());
        root.join(".rosmo/edits").join(format!(
            "{:032x}.json",
            u128::from_be_bytes(hash[..16].try_into().unwrap())
        ))
    }
    pub fn output(root: &Path, source: &Path, still: Option<usize>) -> Result<PathBuf> {
        ensure!(root.is_dir(), "Project folder unavailable");
        let stem = source
            .file_stem()
            .context("Missing clip name")?
            .to_string_lossy();
        let (base, ext) = if let Some(f) = still {
            (format!("{stem}-{f}"), "png")
        } else {
            (format!("{stem}-rosmo"), "mp4")
        };
        for n in 1..=100_000 {
            let name = if n == 1 {
                format!("{base}.{ext}")
            } else {
                format!("{base}-{n}.{ext}")
            };
            let p = root.join(name);
            if !p.try_exists()? && !p.is_symlink() {
                return Ok(p);
            }
        }
        anyhow::bail!("No unused output filename")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_and_linked_media() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let a = Folder::create(&base, "Ski trip")?;
        assert!(a.videos.is_empty());
        for invalid in ["", "../oops", "/tmp", "..", "Ski trip"] {
            assert!(Folder::create(&base, invalid).is_err());
        }
        let local = a.root.join("clip.OsV");
        let external = base.join("clip.OsV");
        for p in [
            &local,
            &external,
            &a.root.join("clip.LRF"),
            &a.root.join(".tmp-encoder.mp4"),
            &a.root.join("a.MOV"),
            &a.root.join("360.mp4"),
        ] {
            fs::write(p, b"untouched")?;
        }
        let b = Folder::open(
            &a.root,
            &[external.clone(), local.clone(), external.clone()],
        )?;
        assert_eq!(b.videos.len(), 4);
        assert_ne!(
            Folder::edit_path(&a.root, &local),
            Folder::edit_path(&a.root, &external)
        );
        for suffix in ["", "-2"] {
            let p = Folder::output(&a.root, &external, None)?;
            assert_eq!(p, a.root.join(format!("clip-rosmo{suffix}.mp4")));
            fs::write(p, b"result")?;
        }
        assert_eq!(
            Folder::output(&a.root, &external, Some(5))?,
            a.root.join("clip-5.png")
        );
        assert_eq!(Folder::open(&a.root, &[])?.videos, b.videos);
        assert_eq!(fs::read(external)?, b"untouched");
        Ok(())
    }
}
