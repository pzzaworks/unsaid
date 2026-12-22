//! What a tool call did, whatever the agent calls its tools.

use serde_json::Value;

use crate::shell;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Read { path: String },
    /// A content search (`grep`) or a name search (`glob`).
    Search { pattern: String, path: Option<String>, names: bool },
    Shell { command: String },
    Write { path: String, added: String, removed: String },
    Fetch { url: String },
}

const PATHS: &[&str] = &["file_path", "filePath", "path", "directory_path", "absolute_path", "target_file", "notebook_path", "filename", "file"];

fn text<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| input.get(key)?.as_str()).filter(|text| !text.is_empty())
}

/// The actions of one tool call. Unknown tools have none.
pub fn actions(name: &str, input: &Value) -> Vec<Action> {
    // Some agents log arguments as a JSON string.
    let parsed;
    let input = match input.as_str().map(serde_json::from_str::<Value>) {
        Some(Ok(value)) => {
            parsed = value;
            &parsed
        }
        _ => input,
    };
    // Qwen Code calls the tools it loads later through another one.
    if name == "tool_call" {
        return input["name"].as_str().filter(|inner| *inner != name).map(|inner| actions(inner, &input["arguments"])).unwrap_or_default();
    }
    // Drop the server or group a tool belongs to: `mcp__fs__read`, `file_system.read`.
    let name = name.rsplit("__").next().unwrap_or(name);
    let name = name.rsplit('.').next().unwrap_or(name).to_lowercase().replace(['_', '-'], "");
    let patch = input.as_str().or_else(|| text(input, &["patch", "patchText", "input", "diff", "command"]));
    if name.contains("patch") {
        return patch.map(patch_writes).unwrap_or_default();
    }
    match name.as_str() {
        "bash" | "shell" | "execcommand" | "localshell" | "runshellcommand" | "runterminalcmd" | "execute" | "terminal"
        | "runcommand" | "runcommands" | "runinterminal" | "executebash" => command(input),
        "read" | "readfile" | "readfiles" | "view" | "viewfile" | "fsread" | "readmanyfiles" | "openfile" | "open" | "openentirefile" | "cat" => reads(input),
        "grep" | "search" | "searchfilecontent" | "grepsearch" | "ripgrep" | "codebasesearch" | "searchfiles" => {
            search(input, false)
        }
        "glob" | "globsearch" | "find" | "findfiles" | "filesearch" | "globfilesearch" => search(input, true),
        "ls" | "list" | "listdir" | "listdirectory" => {
            text(input, PATHS).map(|path| Action::Read { path: path.to_owned() }).into_iter().collect()
        }
        "webfetch" | "fetch" | "browse" | "readurl" | "navigate" => {
            text(input, &["url", "uri"]).map(|url| Action::Fetch { url: url.to_owned() }).into_iter().collect()
        }
        "write" | "writefile" | "createfile" | "create" | "fswrite" => write(input, &["content", "file_text", "contents", "text"]),
        "edit" | "strreplace" | "searchreplace" | "replace" | "editfile" | "strreplaceeditor" | "multiedit"
        | "strreplacebasededittool" | "notebookedit" | "texteditor" | "editor" => edits(input),
        _ => Vec::new(),
    }
}

fn reads(input: &Value) -> Vec<Action> {
    let read = |path: &str| Action::Read { path: path.to_owned() };
    if let Some(path) = text(input, PATHS) {
        return vec![read(path)];
    }
    let list = ["files", "paths", "include"].iter().find_map(|key| input.get(key)?.as_array());
    list.into_iter().flatten().filter_map(|item| item.as_str().or_else(|| text(item, PATHS))).map(read).collect()
}

fn command(input: &Value) -> Vec<Action> {
    // Several scripts in one call, each a line of its own.
    if let Some(scripts) = input.get("commands").and_then(Value::as_array) {
        return scripts.iter().filter_map(Value::as_str).flat_map(|script| command(&Value::from_iter([("command", script)]))).collect();
    }
    let script = match input.get("command").or_else(|| input.get("cmd")).or_else(|| input.get("script")) {
        Some(Value::String(script)) => script.clone(),
        // ["bash", "-lc", "<script>"], or a plain argument list.
        Some(Value::Array(words)) => {
            let words: Vec<&str> = words.iter().filter_map(Value::as_str).collect();
            match words.as_slice() {
                [_, flag, script] if flag.starts_with('-') && flag.ends_with('c') => (*script).to_owned(),
                _ => words.join(" "),
            }
        }
        _ => return Vec::new(),
    };
    let (_, files) = shell::parse(&script);
    let mut out: Vec<Action> = files
        .into_iter()
        .map(|file| Action::Write { path: shell::join(file.cd.as_deref(), &file.path), added: file.body, removed: String::new() })
        .collect();
    // Codex runs `apply_patch <<'EOF'` through its shell.
    if script.contains("*** Begin Patch") {
        out.extend(patch_writes(&script));
    }
    out.push(Action::Shell { command: script });
    out
}

fn search(input: &Value, names: bool) -> Vec<Action> {
    text(input, &["pattern", "query", "regex", "glob", "glob_pattern", "globPattern"])
        .map(|pattern| Action::Search {
            pattern: pattern.to_owned(),
            path: text(input, &["path", "dir_path", "directory", "target_directory"]).map(str::to_owned),
            names,
        })
        .into_iter()
        .collect()
}

fn write(input: &Value, keys: &[&str]) -> Vec<Action> {
    match (text(input, PATHS), text(input, keys)) {
        (Some(path), Some(body)) => {
            vec![Action::Write { path: path.to_owned(), added: body.to_owned(), removed: String::new() }]
        }
        _ => Vec::new(),
    }
}

fn edits(input: &Value) -> Vec<Action> {
    const OLD: &[&str] = &["old_string", "oldString", "old_str", "old_text", "oldText", "search"];
    const NEW: &[&str] = &["new_string", "newString", "new_str", "new_text", "newText", "replace", "new_source", "code_edit"];
    let Some(path) = text(input, PATHS) else { return Vec::new() };
    let one = |edit: &Value| {
        text(edit, NEW).map(|new| Action::Write {
            path: path.to_owned(),
            added: new.to_owned(),
            removed: text(edit, OLD).unwrap_or_default().to_owned(),
        })
    };
    if let Some(list) = input.get("edits").and_then(Value::as_array) {
        return list.iter().filter_map(one).collect();
    }
    one(input).map(|action| vec![action]).unwrap_or_else(|| write(input, &["file_text", "content"]))
}

/// The files a `*** Begin Patch` block or a unified diff writes.
fn patch_writes(patch: &str) -> Vec<Action> {
    let mut out = Vec::new();
    let mut open: Option<(String, String, String)> = None;
    let mut close = |open: &mut Option<(String, String, String)>| {
        if let Some((path, added, removed)) = open.take()
            && !added.is_empty()
        {
            out.push(Action::Write { path, added, removed });
        }
    };
    for line in patch.lines() {
        let header = ["*** Add File: ", "*** Update File: ", "+++ b/", "+++ "].iter().find_map(|mark| line.strip_prefix(mark));
        if let Some(path) = header {
            close(&mut open);
            open = Some((path.trim().to_owned(), String::new(), String::new()));
        } else if let Some(path) = line.strip_prefix("*** Move to: ") {
            if let Some(file) = &mut open {
                file.0 = path.trim().to_owned();
            }
        } else if line.starts_with("***") || line.starts_with("--- ") {
            close(&mut open);
        } else if let Some((_, added, removed)) = &mut open {
            let (buffer, text) = match line.split_at_checked(1) {
                Some(("+", text)) => (added, text),
                Some(("-", text)) => (removed, text),
                _ => continue,
            };
            buffer.push_str(text);
            buffer.push('\n');
        }
    }
    close(&mut open);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_inside_a_call() {
        let input = serde_json::json!({"name": "read_file", "arguments": {"file_path": "/r/a"}});
        assert_eq!(actions("tool_call", &input), [Action::Read { path: "/r/a".into() }]);
        assert!(actions("tool_call", &serde_json::json!({"file_path": "/r/a"})).is_empty());
    }

    #[test]
    fn same_edit_from_three_agents() {
        let claude = actions("Edit", &json!({"file_path": "a.rs", "old_string": "1", "new_string": "2"}));
        let opencode = actions("edit", &json!({"filePath": "a.rs", "oldString": "1", "newString": "2"}));
        assert_eq!(claude, opencode);
        let codex = actions("apply_patch", &json!("*** Begin Patch\n*** Update File: a.rs\n@@\n-1\n+2\n*** End Patch"));
        assert_eq!(codex, [Action::Write { path: "a.rs".into(), added: "2\n".into(), removed: "1\n".into() }]);
    }

    #[test]
    fn batched_reads_and_commands() {
        let read = |path: &str| Action::Read { path: path.into() };
        assert_eq!(actions("read_files", &json!({"files": [{"path": "a"}, {"path": "b", "start_line": 1}]})), [read("a"), read("b")]);
        assert_eq!(actions("read_many_files", &json!({"include": ["a", "b"]})), [read("a"), read("b")]);
        let run = |command: &str| Action::Shell { command: command.into() };
        assert_eq!(actions("run_commands", &json!({"commands": ["ls", "cat a"]})), [run("ls"), run("cat a")]);
        assert_eq!(actions("open_entire_file", &json!({"path": "a"})), [read("a")]);
        let swap = [Action::Write { path: "a".into(), added: "2".into(), removed: "1".into() }];
        assert_eq!(actions("search_replace", &json!({"file_path": "a", "search": "1", "replace": "2"})), swap);
        assert_eq!(actions("editor", &json!({"path": "a", "new_text": "x"})), [Action::Write { path: "a".into(), added: "x".into(), removed: String::new() }]);
    }

    #[test]
    fn grouped_tool_names() {
        assert_eq!(actions("file_system.read_file", &json!({"file_path": "a"})), actions("mcp__fs__read_file", &json!({"path": "a"})));
    }

    #[test]
    fn heredocs_count_as_writes() {
        let found = actions("Bash", &json!({"command": "cd web && cat > a.ts <<'E'\nx\nE"}));
        assert_eq!(found[0], Action::Write { path: "web/a.ts".into(), added: "x\n".into(), removed: String::new() });
        assert!(matches!(found[1], Action::Shell { .. }));
    }

    #[test]
    fn string_arguments_and_argv_commands() {
        let found = actions("shell", &json!("{\"command\":[\"bash\",\"-lc\",\"rg foo\"]}"));
        assert_eq!(found, [Action::Shell { command: "rg foo".into() }]);
    }
}
