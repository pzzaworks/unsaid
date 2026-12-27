//! Installs the skill that tells coding agents when to ask a tool by themselves.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

/// A line of the skill that marks the file as ours to replace or delete.
fn mark(tool: &str) -> String {
    format!("<!-- Written by `{tool} init`.")
}

/// The folders for skills under a home or a project. Claude Code reads the
/// first; Codex, OpenCode, Gemini and others read the second.
pub fn folders(root: &Path) -> [PathBuf; 2] {
    [".claude/skills", ".agents/skills"].map(|dir| root.join(dir))
}

fn file(tool: &str, folder: &Path) -> PathBuf {
    folder.join(tool).join("SKILL.md")
}

/// Whether there is a file, and whether the tool wrote it.
fn ours(tool: &str, file: &Path) -> anyhow::Result<Option<bool>> {
    match std::fs::read(file) {
        Ok(text) => Ok(Some(String::from_utf8_lossy(&text).contains(&mark(tool)))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// Writes the skill, says so, and returns how many places did not take it. One
/// that fails does not keep the others from theirs.
pub fn install(tool: &str, text: &str, folders: &[PathBuf]) -> usize {
    let text = format!("{}\n\n{} Remove it with `{tool} init --remove`. -->\n", text.trim_end(), mark(tool));
    let write = |file: &Path| {
        if ours(tool, file)? == Some(false) {
            bail!("{} was not written by {tool}", file.display());
        }
        std::fs::create_dir_all(file.parent().expect("a file in a folder")).and_then(|()| std::fs::write(file, &text)).with_context(|| format!("cannot write {}", file.display()))
    };
    each(tool, folders, |file| write(file).map(|()| Some(format!("{}", file.display()))))
}

/// Goes through every place, says what was done there, and counts the ones that stayed as they were.
fn each(tool: &str, folders: &[PathBuf], work: impl Fn(&Path) -> anyhow::Result<Option<String>>) -> usize {
    let mut left = 0;
    for file in folders.iter().map(|folder| file(tool, folder)) {
        match work(&file) {
            Ok(Some(done)) => println!("{:<10} {done}", "skill"),
            Ok(None) => {}
            Err(error) => {
                println!("{:<10} left alone: {error:#}", "skill");
                left += 1;
            }
        }
    }
    left
}

/// Takes out what [`install`] wrote, and returns how many places it could not clear.
/// A skill of the user's own stays, and is no failure.
pub fn remove(tool: &str, folders: &[PathBuf]) -> usize {
    each(tool, folders, |file| match ours(tool, file)? {
        None => Ok(None),
        Some(false) => Ok(Some(format!("left alone: {} was not written by {tool}", file.display()))),
        Some(true) => {
            std::fs::remove_file(file).with_context(|| format!("cannot remove {}", file.display()))?;
            // Goes only when nothing else is in it.
            let _ = std::fs::remove_dir(file.parent().expect("a file in a folder"));
            Ok(Some(format!("removed from {}", file.display())))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_removes_only_its_own_files() {
        let home = tempfile::tempdir().unwrap();
        let folders = folders(home.path());
        let [claude, agents] = [0, 1].map(|at| file("a", &folders[at]));
        assert_eq!((install("a", "old", &folders), install("a", "new\n", &folders)), (0, 0), "a second run updates the first");
        assert_eq!(std::fs::read_to_string(&claude).unwrap(), "new\n\n<!-- Written by `a init`. Remove it with `a init --remove`. -->\n");
        std::fs::write(&agents, "mine").unwrap();
        assert_eq!(install("a", "new", &folders), 1);
        assert_eq!(remove("a", &folders), 0);
        assert_eq!(std::fs::read_to_string(&agents).unwrap(), "mine");
        assert!(!claude.parent().unwrap().exists() && folders[0].exists());
    }

    #[test]
    fn a_place_that_cannot_be_written_does_not_stop_the_next() {
        let home = tempfile::tempdir().unwrap();
        let folders = folders(home.path());
        std::fs::write(home.path().join(".claude"), "a file").unwrap();
        assert_eq!((install("a", "text", &folders), file("a", &folders[1]).exists()), (1, true));
        assert_eq!((remove("a", &folders), file("a", &folders[1]).exists()), (1, false));
    }
}
