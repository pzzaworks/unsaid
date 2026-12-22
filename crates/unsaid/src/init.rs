//! Installs the skill that tells coding agents when to ask before they build.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;

const SKILL: &str = include_str!("skill.md");
/// A line of the skill that marks the file as ours to replace or delete.
const MARK: &str = "<!-- Written by `unsaid init`.";

/// Claude Code reads the first; Codex, Gemini and others read the second.
fn files(root: &Path) -> [PathBuf; 2] {
    [".claude", ".agents"].map(|dir| root.join(dir).join("skills/unsaid/SKILL.md"))
}

/// The folder the skill goes to: the home folder, or the top of this project.
pub fn root(project: bool) -> anyhow::Result<PathBuf> {
    if !project {
        return std::env::home_dir().filter(|home| home.is_absolute()).context("no home folder");
    }
    let here = std::env::current_dir()?;
    Ok(here.ancestors().find(|dir| dir.join(".git").exists()).unwrap_or(&here).to_owned())
}

/// Whether there is a file, and whether unsaid wrote it.
fn ours(file: &Path) -> anyhow::Result<Option<bool>> {
    match std::fs::read(file) {
        Ok(text) => Ok(Some(String::from_utf8_lossy(&text).contains(MARK))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// Writes the skill and returns whether every place took it.
pub fn install(root: &Path) -> anyhow::Result<bool> {
    let mut all = true;
    for file in files(root) {
        if ours(&file)? == Some(false) {
            println!("left alone  {} (not written by unsaid)", file.display());
            all = false;
            continue;
        }
        let write = || std::fs::create_dir_all(file.parent().expect("a file in a folder")).and_then(|()| std::fs::write(&file, SKILL));
        write().with_context(|| format!("cannot write {}", file.display()))?;
        println!("wrote       {}", file.display());
    }
    Ok(all)
}

pub fn remove(root: &Path) -> anyhow::Result<()> {
    for file in files(root) {
        match ours(&file)? {
            None => println!("not there   {}", file.display()),
            Some(false) => println!("left alone  {} (not written by unsaid)", file.display()),
            Some(true) => {
                std::fs::remove_file(&file).with_context(|| format!("cannot remove {}", file.display()))?;
                // Goes only when nothing else is in it.
                let _ = std::fs::remove_dir(file.parent().expect("a file in a folder"));
                println!("removed     {}", file.display());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_removes_only_its_own_files() {
        let home = tempfile::tempdir().unwrap();
        let [claude, agents] = files(home.path());
        assert!(install(home.path()).unwrap() && install(home.path()).unwrap(), "a second run updates the first");
        assert_eq!(std::fs::read_to_string(&claude).unwrap(), SKILL);
        std::fs::write(&agents, "mine").unwrap();
        assert!(!install(home.path()).unwrap());
        remove(home.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&agents).unwrap(), "mine");
        assert!(!claude.parent().unwrap().exists() && home.path().join(".claude/skills").exists());
    }

    #[test]
    fn the_skill_is_marked_and_has_its_frontmatter() {
        assert!(SKILL.starts_with("---\nname: unsaid\ndescription: ") && SKILL.contains(MARK));
    }
}
