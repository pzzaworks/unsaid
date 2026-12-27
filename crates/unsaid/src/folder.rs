//! The projects around a conversation: those inside the folder it was held in,
//! and those beside the repository it was held in.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use agent_sessions::pages;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::said::{Saying, same, telling};

/// The projects in a folder that is none itself: every folder in it that is a
/// repository or holds one.
pub struct Projects {
    names: Vec<String>,
    /// Their names as a call has them: at the start of a path, or below the folder.
    path: Regex,
}

impl Projects {
    /// None in a repository, and none where there is only one to be meant.
    pub fn inside(root: &Path) -> Option<Self> {
        if root.join(".git").exists() {
            return None;
        }
        let folders = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()).collect::<Vec<_>>();
        let holds = |dir: &PathBuf| dir.join(".git").exists() || folders(dir).iter().any(|inner| inner.join(".git").exists());
        let names: Vec<String> = folders(root).iter().filter(|dir| holds(dir)).filter_map(|dir| Some(dir.file_name()?.to_str()?.to_owned())).filter(|name| !name.starts_with('.')).collect();
        if names.len() < 2 {
            return None;
        }
        let any = names.iter().map(|name| regex::escape(name)).collect::<Vec<_>>().join("|");
        let path = Regex::new(&format!(r#"(?:{}/|(?:^|[\s"'=(])(?:\./)?)({any})(?:[/"'\s;)\\]|$)"#, regex::escape(&root.to_string_lossy()))).ok()?;
        Some(Self { names, path })
    }

    /// Those that a call went into.
    pub fn touched(&self, call: &str) -> BTreeSet<String> {
        self.path.captures_iter(call).map(|found| found[1].to_owned()).collect()
    }

    /// Those that a text names, with whatever ending the language puts behind a name.
    pub fn named(&self, text: &str) -> BTreeSet<String> {
        let words: Vec<String> = text.split(|sign: char| !sign.is_alphanumeric() && !matches!(sign, '-' | '_')).map(str::to_lowercase).collect();
        let names = |name: &&String| {
            let small = name.to_lowercase();
            words.iter().any(|word| if small.chars().count() < 4 { *word == small } else { word.starts_with(&small) })
        };
        self.names.iter().filter(names).cloned().collect()
    }
}

/// A rule, and the day it was said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Rule {
    at: String,
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    noted: Vec<String>,
}

/// What a rule is about, by its note where it has one: that is English in every project.
fn subject(text: &str, noted: &[String]) -> BTreeSet<String> {
    if noted.is_empty() { telling(text) } else { telling(&noted.join(" ")) }
}

/// The folder in which someone keeps this project beside others, and the name
/// the project has there. `shop/shop` and `shop/shop-web` are both `shop`.
fn holder(repo: &Path) -> Option<(PathBuf, String)> {
    let name = |dir: &Path| dir.file_name().map(|name| name.to_string_lossy().into_owned());
    let (mut own, mut above) = (repo, repo.parent()?);
    while let (Some(inner), Some(outer)) = (name(own), name(above))
        && inner.starts_with(&outer)
    {
        (own, above) = (above, above.parent()?);
    }
    Some((above.to_path_buf(), name(own)?))
}

/// Rules that the user gave in at least two other projects of the same folder,
/// and not here, the one of most projects first. Those of this project are
/// noted down for the others. Folders are kept apart, because someone who
/// works for two companies keeps their projects in two.
pub fn everywhere(repo: &Path, own: &[Saying]) -> Vec<(Saying, usize)> {
    const MOST: usize = 5;
    let Some((folder, name)) = holder(repo) else { return Vec::new() };
    let file = pages::store("unsaid-rules", &folder);
    let mut all: BTreeMap<PathBuf, Vec<Rule>> = std::fs::read_to_string(&file).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let rules: Vec<Rule> = own.iter().map(|saying| Rule { at: saying.at.clone(), text: saying.text.clone(), noted: saying.noted.clone() }).collect();
    let before = all.len();
    all.retain(|repo, _| repo.exists());
    if before != all.len() || all.get(repo).map_or(!rules.is_empty(), |known| *known != rules) {
        all.insert(repo.to_path_buf(), rules);
        // Without it the next session only knows less of the other projects.
        if let Err(error) = serde_json::to_string(&all).map_err(Into::into).and_then(|text| pages::write(&file, &text)) {
            eprintln!("unsaid: {error:#}");
        }
    }
    let heard: Vec<BTreeSet<String>> = own.iter().map(|saying| subject(&saying.text, &saying.noted)).collect();
    let others = all.iter().filter_map(|(repo, rules)| Some((holder(repo)?.1, rules))).filter(|(other, _)| *other != name);
    let mut others: Vec<(String, &Rule, BTreeSet<String>)> = others.flat_map(|(other, rules)| rules.iter().map(move |rule| (other.clone(), rule, subject(&rule.text, &rule.noted)))).collect();
    others.sort_by(|a, b| b.1.at.cmp(&a.1.at));
    let mut out: Vec<(Saying, usize)> = Vec::new();
    let mut told: Vec<&BTreeSet<String>> = heard.iter().collect();
    for (_, rule, words) in &others {
        if told.iter().any(|known| same(known, words)) {
            continue;
        }
        told.push(words);
        // Said once above two projects, it was not said twice.
        let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
        others.iter().filter(|(_, _, other)| same(other, words)).for_each(|(name, rule, _)| {
            seen.entry(&rule.at).or_insert(name);
        });
        let projects = seen.values().collect::<BTreeSet<_>>().len();
        if projects > 1 {
            out.push((Saying { at: rule.at.clone(), text: rule.text.clone(), noted: rule.noted.clone(), ..Saying::default() }, projects));
        }
    }
    out.sort_by_key(|(_, projects)| std::cmp::Reverse(*projects));
    out.truncate(MOST);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_in_a_folder_are_known_by_name_and_by_path() {
        let dir = tempfile::tempdir().unwrap();
        for repo in ["shop/shop", "shop/shop-web", "blog", "notes/a"] {
            std::fs::create_dir_all(dir.path().join(repo).join(if repo == "notes/a" { "b" } else { ".git" })).unwrap();
        }
        let projects = Projects::inside(dir.path()).unwrap();
        let set = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>();
        assert_eq!(projects.touched(&format!("{{\"command\":\"cd {}/shop/shop && ls\"}}", dir.path().display())), set(&["shop"]));
        assert_eq!(projects.touched("{\"command\":\"cat blog/a.ts notes/x\"}"), set(&["blog"]));
        assert_eq!(projects.touched("{\"command\":\"cat /elsewhere/blog/a.ts\"}"), set(&[]));
        assert_eq!(projects.named("the texts of Shop's and of blog-posts"), set(&["blog", "shop"]));
        assert_eq!(projects.named("a workshop"), set(&[]));
        assert!(Projects::inside(&dir.path().join("blog")).is_none(), "a repository is one project");
        assert!(Projects::inside(&dir.path().join("notes")).is_none());
    }

    #[test]
    fn a_project_is_kept_beside_others() {
        let of = |path: &str| holder(Path::new(path)).map(|(folder, name)| (folder.display().to_string(), name));
        assert_eq!(of("/code/shop"), Some(("/code".into(), "shop".into())));
        assert_eq!(of("/code/shop/shop-web"), Some(("/code".into(), "shop".into())));
        assert_eq!(of("/code/client/api"), Some(("/code/client".into(), "api".into())));
    }
}
