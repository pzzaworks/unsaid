//! Finds the transcripts that can concern a repository.

use std::path::{Path, PathBuf};

use rayon::prelude::*;
use serde_json::Value;
use walkdir::WalkDir;

use crate::model::Session;
use crate::{hook, parse};

/// A transcript that has not been read yet.
#[derive(Debug, Clone)]
pub struct Source {
    pub agent: String,
    pub file: PathBuf,
    /// The conversation's row, for agents that keep one database.
    pub id: Option<String>,
    pub cwd: Option<PathBuf>,
}

impl Source {
    /// Whether it lies among the logs of the subagents of another conversation.
    pub fn is_helper(&self) -> bool {
        self.agent == "claude" && self.file.components().any(|part| part.as_os_str() == "subagents")
    }

    /// The latest moment it can tell of. A database holds many conversations,
    /// and part of it may lie in a file of its own, so its time says nothing.
    fn last(&self) -> Option<String> {
        let changed = self.file.metadata().ok().filter(|_| self.id.is_none())?.modified().ok()?;
        let since = changed.duration_since(std::time::UNIX_EPOCH).ok()?;
        // Logs may round up to the next second.
        Some(parse::iso(i64::try_from(since.as_millis()).ok()? + 1000))
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

fn data_home() -> PathBuf {
    env_dir("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local/share"))
}

fn walk(agent: &str, root: &Path, keep: impl Fn(&Path) -> bool) -> Vec<Source> {
    WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && keep(entry.path()))
        .map(|entry| Source { agent: agent.to_owned(), file: entry.into_path(), id: None, cwd: None })
        .collect()
}

fn is_jsonl(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "jsonl")
}

/// A session's log, not the journal a workflow keeps beside those of its agents.
fn is_claude(path: &Path) -> bool {
    is_jsonl(path) && path.file_name().is_some_and(|name| name != "journal.jsonl")
}

/// The logs of the subagents that worked for the conversation in `log`. Claude
/// Code keeps them in a folder beside it, those of a workflow one level deeper.
pub fn helpers(log: &Path) -> Vec<PathBuf> {
    walk("claude", &log.with_extension("").join("subagents"), is_claude).into_iter().map(|source| source.file).collect()
}

fn rows(agent: &str, file: &Path, sql: &str) -> Vec<Source> {
    let read = || -> anyhow::Result<Vec<Source>> {
        let db = parse::open_db(file)?;
        let mut statement = db.prepare(sql)?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))?;
        let source = |(id, cwd): (String, Option<String>)| Source {
            agent: agent.to_owned(),
            file: file.to_path_buf(),
            id: Some(id),
            cwd: cwd.map(PathBuf::from),
        };
        Ok(rows.filter_map(Result::ok).map(source).collect())
    };
    if file.is_file() { read().unwrap_or_default() } else { Vec::new() }
}

fn opencode_rows(agent: &str, file: &Path) -> Vec<Source> {
    let found = rows(agent, file, "SELECT id, directory FROM session_v2");
    if found.is_empty() { rows(agent, file, "SELECT id, directory FROM session") } else { found }
}

/// Whether work done in `cwd` can touch `repo`: inside it, or above it.
fn related(cwd: &Path, repo: &Path) -> bool {
    cwd.starts_with(repo) || repo.starts_with(cwd)
}

fn claude_slug(path: &Path) -> String {
    path.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Every transcript on this machine that may concern one of `roots`.
pub fn discover(roots: &[impl AsRef<Path>]) -> Vec<Source> {
    let mut out = Vec::new();
    let near = |cwd: &Path| roots.iter().any(|root| related(cwd, root.as_ref()));

    // Claude Code names a project folder after the path it was started in.
    let slugs: Vec<String> = roots.iter().map(|root| claude_slug(root.as_ref())).collect();
    let projects = env_dir("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home().join(".claude")).join("projects");
    for entry in std::fs::read_dir(projects).into_iter().flatten().filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if slugs.iter().any(|slug| name.starts_with(slug) || slug.starts_with(&name)) {
            out.extend(walk("claude", &entry.path(), is_claude));
        }
    }

    let codex = env_dir("CODEX_HOME").unwrap_or_else(|| home().join(".codex"));
    out.extend(walk("codex", &codex.join("sessions"), is_jsonl));
    out.extend(walk("codex", &codex.join("archived_sessions"), is_jsonl));

    let gemini = env_dir("GEMINI_CLI_HOME").unwrap_or_else(home).join(".gemini/tmp");
    out.extend(walk("gemini", &gemini, |path| is_jsonl(path) && path.components().any(|part| part.as_os_str() == "chats")));

    let qwen = env_dir("QWEN_RUNTIME_DIR").or_else(|| env_dir("QWEN_HOME")).unwrap_or_else(|| home().join(".qwen"));
    out.extend(walk("qwen", &qwen.join("projects"), is_jsonl));

    let pi = env_dir("PI_CODING_AGENT_SESSION_DIR")
        .unwrap_or_else(|| env_dir("PI_CODING_AGENT_DIR").unwrap_or_else(|| home().join(".pi/agent")).join("sessions"));
    out.extend(walk("pi", &pi, is_jsonl));

    let kimi = env_dir("KIMI_CODE_HOME").unwrap_or_else(|| home().join(".kimi-code"));
    out.extend(walk("kimi", &kimi.join("sessions"), |path| path.file_name().is_some_and(|name| name == "wire.jsonl")));

    let grok = env_dir("GROK_HOME").unwrap_or_else(|| home().join(".grok"));
    out.extend(walk("grok", &grok.join("sessions"), |path| path.file_name().is_some_and(|name| name == "chat_history.jsonl")));

    out.extend(walk("droid", &home().join(".factory/sessions"), is_jsonl));

    // Letta Code keeps a conversation here only when it runs on this machine.
    let letta = home().join(".letta/lc-local-backend/conversations");
    out.extend(walk("letta", &letta, |path| path.file_name().is_some_and(|name| name == "messages.jsonl")));

    let codebuddy = env_dir("CODEBUDDY_CONFIG_DIR").unwrap_or_else(|| home().join(".codebuddy"));
    out.extend(walk("codebuddy", &codebuddy.join("projects"), is_jsonl));

    out.extend(opencode_rows("opencode", &data_home().join("opencode/opencode.db")));
    out.extend(opencode_rows("kilo", &data_home().join("kilo/kilo.db")));

    // ForgeCode keeps the folder only in the first message it sends.
    let forge = "SELECT conversation_id, substr(context, instr(context, '<current_working_directory>') + 27, \
        instr(context, '</current_working_directory>') - instr(context, '<current_working_directory>') - 27) \
        FROM conversations WHERE instr(context, '</current_working_directory>') > 0";
    out.extend(rows("forgecode", &home().join(".forge/.forge.db"), forge));

    out.extend(rows("goose", &data_home().join("goose/sessions/sessions.db"), "SELECT id, working_dir FROM sessions"));

    let crush = env_dir("CRUSH_GLOBAL_DATA").unwrap_or_else(|| data_home().join("crush")).join("projects.json");
    let listed: Value = std::fs::read_to_string(crush).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    for project in listed["projects"].as_array().into_iter().flatten() {
        let Some(path) = project["path"].as_str().map(PathBuf::from).filter(|path| near(path)) else { continue };
        let data = project["data_dir"].as_str().map(PathBuf::from).filter(|dir| dir.is_absolute()).unwrap_or_else(|| path.join(".crush"));
        let mut found = rows("crush", &data.join("crush.db"), "SELECT id, NULL FROM sessions");
        found.iter_mut().for_each(|source| source.cwd = Some(path.clone()));
        out.extend(found);
    }

    for root in roots.iter().map(AsRef::as_ref) {
        let aider = root.join(".aider.chat.history.md");
        if aider.is_file() {
            out.push(Source { agent: "aider".into(), file: aider, id: None, cwd: Some(root.to_path_buf()) });
        }
    }

    let cline = walk("cline", &home().join(".cline/data/sessions"), |path| path.to_string_lossy().ends_with(".messages.json"));
    // Cline's own log says more than what a hook recorded of the same work.
    let logged = !cline.is_empty();
    out.extend(cline);
    out.extend(walk("captured", &hook::root(), |path| is_jsonl(path) && !(logged && path.parent().is_some_and(|dir| dir.ends_with("cline")))));
    out.retain(|source| source.cwd.as_deref().is_none_or(near));
    out
}

/// Reads one transcript.
pub fn load(source: &Source) -> anyhow::Result<Session> {
    let id = source.id.as_deref().unwrap_or_default();
    match source.agent.as_str() {
        "claude" => parse::claude(&source.file),
        "codex" => parse::codex(&source.file),
        "opencode" | "kilo" => parse::opencode(&source.agent, &source.file, id, source.cwd.clone()),
        "goose" | "crush" => parse::message_table(&source.agent, &source.file, id, source.cwd.clone()),
        "kimi" => parse::kimi(&source.file),
        "grok" => parse::grok(&source.file),
        "codebuddy" => parse::codebuddy(&source.file),
        "forgecode" => parse::forge(&source.file, id, source.cwd.clone()),
        "aider" => parse::aider(&source.file),
        "cline" => parse::cline(&source.file),
        "captured" => parse::captured(&source.file),
        agent => {
            let mut session = parse::messages(agent, &source.file, parse::records(&source.file)?);
            if agent == "letta" {
                // Every conversation has the same file name, in a folder of its own.
                session.id = source.file.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
            }
            session.cwd = session.cwd.take().or_else(|| project_root(&source.file));
            Ok(session)
        }
    }
}

// Gemini CLI writes the folder beside its chats instead of inside them.
fn project_root(file: &Path) -> Option<PathBuf> {
    file.ancestors().take(6).find_map(|dir| std::fs::read_to_string(dir.join(".project_root")).ok()).map(|text| text.trim().into())
}

/// Loads every transcript related to one of `roots` in parallel and maps it,
/// dropping each session as soon as it was looked at. Unreadable transcripts
/// are counted.
pub fn map_sessions<T: Send>(roots: &[impl AsRef<Path> + Sync], map: impl Fn(&Session) -> Option<T> + Sync) -> (Vec<T>, usize) {
    map_sources(&discover(roots), roots, map)
}

/// The same for transcripts that were found already.
pub fn map_sources<T: Send>(sources: &[Source], roots: &[impl AsRef<Path> + Sync], map: impl Fn(&Session) -> Option<T> + Sync) -> (Vec<T>, usize) {
    let results: Vec<Result<Option<T>, ()>> = sources
        .par_iter()
        .map(|source| {
            let session = load(source).map_err(|_| ())?;
            let near = session.cwd.as_deref().is_some_and(|cwd| roots.iter().any(|root| related(cwd, root.as_ref())));
            Ok(if near { map(&session) } else { None })
        })
        .collect();
    let failed = results.iter().filter(|result| result.is_err()).count();
    (results.into_iter().filter_map(Result::ok).flatten().collect(), failed)
}

/// What `map` makes of the session that it dates the latest. Reading starts
/// with the file that changed last, and ends where no other can tell of
/// anything later.
pub fn latest<T: Send>(mut sources: Vec<Source>, roots: &[impl AsRef<Path> + Sync], map: impl Fn(&Session) -> Option<(Option<String>, T)> + Sync) -> Option<T> {
    // The first few often suffice. The longer it takes, the older is what is
    // wanted, and the more reading side by side gains over stopping early.
    let mut some = 4;
    sources.sort_by_cached_key(|source| std::cmp::Reverse(source.last().map_or((true, String::new()), |at| (false, at))));
    let mut best: Option<(Option<String>, T)> = None;
    let mut left = sources.as_slice();
    while let Some(youngest) = left.first() {
        let done = best.as_ref().and_then(|(at, _)| at.as_ref()).is_some_and(|at| youngest.last().is_some_and(|last| last < *at));
        if done {
            break;
        }
        let (next, older) = left.split_at(left.len().min(some));
        (left, some) = (older, some * 2);
        best = map_sources(next, roots, &map).0.into_iter().chain(best).max_by(|(a, _), (b, _)| a.cmp(b));
    }
    best.map(|(_, found)| found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_subagents_of_a_conversation() {
        let folder = tempfile::tempdir().unwrap();
        let deep = folder.path().join("one/subagents/workflows/run");
        std::fs::create_dir_all(&deep).unwrap();
        let log = folder.path().join("one.jsonl");
        let own = [folder.path().join("one/subagents/agent-a.jsonl"), deep.join("agent-b.jsonl")];
        own.iter().chain([&log, &deep.join("journal.jsonl"), &folder.path().join("two.jsonl")]).for_each(|file| std::fs::write(file, "").unwrap());
        let mut found = helpers(&log);
        found.sort();
        assert_eq!(found, own);
        assert!(helpers(&folder.path().join("two.jsonl")).is_empty());
    }

    #[test]
    fn the_latest_session_is_found_without_reading_the_older_ones() {
        let folder = tempfile::tempdir().unwrap();
        let log = |name: &str, day: u64, broken: bool| {
            let file = folder.path().join(format!("{name}.jsonl"));
            let at = format!("2026-01-{day:02}T10:00:00.000Z");
            std::fs::write(&file, format!("{{\"type\":\"user\",\"cwd\":\"/shop\",\"timestamp\":\"{at}\",\"message\":{{\"content\":\"hi\"}}}}\n")).unwrap();
            let days = if broken { 20_454 + 40 } else { 20_454 + day - 1 };
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(days * 86_400 + 36_000)).unwrap();
            Source { agent: "claude".into(), file, id: None, cwd: None }
        };
        let read = std::sync::Mutex::new(Vec::new());
        let newest = |sources: Vec<Source>| {
            read.lock().unwrap().clear();
            latest(sources, &["/shop"], |session| {
                read.lock().unwrap().push(session.id.clone());
                Some((session.events.last().and_then(|event| event.at.clone()), session.id.clone()))
            })
        };
        let days: Vec<Source> = (1..=12).map(|day| log(&format!("day-{day:02}"), day, false)).collect();
        assert_eq!(newest(days.clone()).as_deref(), Some("day-12"));
        assert_eq!(read.lock().unwrap().len(), 4, "the rest is older than what was found");
        // A file that was touched later than its last word proves nothing yet.
        let touched = days.into_iter().take(9).chain((1..=4).map(|day| log(&format!("touched-{day}"), day, true))).collect();
        assert_eq!(newest(touched).as_deref(), Some("day-09"));
        assert!(newest(Vec::new()).is_none());
    }

    #[test]
    fn relatedness_is_by_folder_not_by_prefix() {
        assert!(related(Path::new("/a"), Path::new("/a/b")));
        assert!(related(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(!related(Path::new("/a/bc"), Path::new("/a/b")));
    }
}
