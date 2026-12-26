//! Keeps what a tool took from each conversation of a project, so that only
//! new and grown logs are read again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::Context;
use rayon::prelude::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::discover::{Source, discover, load};
use crate::{Session, hook};

/// Size and time of a log, as they were when it was read.
type Stamp = (u64, u64);

#[derive(Debug, Serialize, Deserialize)]
struct Page<T> {
    stamp: Stamp,
    kept: T,
}

#[derive(Debug, Serialize, Deserialize)]
struct Book<T> {
    repo: PathBuf,
    pages: BTreeMap<String, Page<T>>,
}

/// The file in which a tool keeps something about a project.
pub fn store(tool: &str, repo: &Path) -> PathBuf {
    let name: String = repo.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    // The end of a long path tells projects apart, the start does not.
    let from = name.len().saturating_sub(180);
    hook::root().join(tool).join(format!("{}.json", &name[from..]))
}

/// Replaces a file at once. It may hold someone's own words, so only the owner may read it.
pub fn write(file: &Path, text: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(file.parent().context("the store has no folder")?)?;
    let draft = file.with_extension(std::process::id().to_string());
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(&draft)?, text.as_bytes())?;
    Ok(std::fs::rename(&draft, file)?)
}

fn stamp(source: &Source) -> Stamp {
    let of = |file: &Path| {
        let about = file.metadata().ok()?;
        let at = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some((about.len(), u64::try_from(at.as_millis()).ok()?))
    };
    // A database keeps its newest rows in a file beside it.
    let mut beside = source.file.clone().into_os_string();
    beside.push("-wal");
    let (own, wal) = (of(&source.file).unwrap_or_default(), of(Path::new(&beside)).unwrap_or_default());
    (own.0 + wal.0, own.1.max(wal.1))
}

/// What `take` finds in every conversation that may concern a project: `roots`
/// are its folder and those of its worktrees. Logs of subagents are left out.
pub fn read<T>(tool: &str, roots: &[PathBuf], take: impl Fn(&Session) -> T + Sync) -> Vec<T>
where
    T: Serialize + DeserializeOwned + Default + Send,
{
    let Some(repo) = roots.first() else { return Vec::new() };
    let file = store(tool, repo);
    let kept: Option<Book<T>> = std::fs::read_to_string(&file).ok().and_then(|text| serde_json::from_str(&text).ok());
    // Two long paths may share an ending, so the store names its project.
    let mut book = kept.filter(|book| book.repo == *repo).unwrap_or_else(|| Book { repo: repo.clone(), pages: BTreeMap::new() });
    let logs = discover(roots).into_iter().filter(|source| !source.is_helper());
    let logs: Vec<(String, Stamp, Source)> = logs.map(|source| (format!("{}#{}", source.file.display(), source.id.as_deref().unwrap_or_default()), stamp(&source), source)).collect();
    let before = book.pages.len();
    let there: BTreeSet<&String> = logs.iter().map(|(name, ..)| name).collect();
    book.pages.retain(|name, _| there.contains(name));
    let gone = book.pages.len() != before;
    let fresh: Vec<_> = logs.iter().filter(|(name, stamp, _)| book.pages.get(name).is_none_or(|page| page.stamp != *stamp)).collect();
    let new: Vec<_> = fresh
        .into_par_iter()
        .map(|(name, stamp, source)| {
            let kept = load(source).ok().filter(|session| !session.sidechain).map(|session| take(&session));
            (name.clone(), Page { stamp: *stamp, kept: kept.unwrap_or_default() })
        })
        .collect();
    if gone || !new.is_empty() {
        book.pages.extend(new);
        // Without the store the next session only reads everything again.
        if let Err(error) = serde_json::to_string(&book).map_err(Into::into).and_then(|text| write(&file, &text)) {
            eprintln!("{tool}: {error:#}");
        }
    }
    book.pages.into_values().map(|page| page.kept).collect()
}
