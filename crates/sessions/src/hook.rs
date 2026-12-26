//! Capture for agents whose own logs cannot be read: their hooks pipe one JSON
//! payload per event into `<tool> hook`, which appends it to a neutral log.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde_json::{Value, json};

use crate::action::{Action, actions};
use crate::model::{Event, EventKind, Session};
use crate::parse::{iso, text_of};

/// Where captured sessions live.
pub fn root() -> PathBuf {
    if let Some(dir) = std::env::var_os("AGENT_SESSIONS_DIR") {
        return dir.into();
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from).join("agent-sessions")
}

fn first<'a>(payload: &'a Value, keys: &[&str]) -> &'a Value {
    keys.iter().find_map(|key| payload.get(key)).unwrap_or(&Value::Null)
}

// Ids and agent names become file names, so only a safe alphabet passes.
fn safe(name: &str) -> String {
    name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(80).collect()
}

/// The neutral record for a hook payload, or `None` when it holds no event.
pub fn record(agent: &str, payload: &Value) -> Option<Value> {
    let event = first(payload, &["hook_event_name", "hookEventName", "hookName", "event", "type"]).as_str().unwrap_or_default().to_lowercase();
    // Junie runs hooks from its own folder and names the project apart.
    let cwd = first(payload, &["project_path", "cwd", "workingDirectory"]).as_str().or_else(|| first(payload, &["workspace_roots", "workspaceRoots"])[0].as_str());
    let at = match first(payload, &["timestamp", "at"]) {
        Value::String(time) => Some(time.clone()),
        Value::Number(epoch) => epoch.as_i64().map(iso),
        // Many payloads carry no time; hooks run as the event happens.
        _ => SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|passed| i64::try_from(passed.as_millis()).ok()).map(iso),
    };
    let base = |role: &str, text: String| json!({ "agent": agent, "cwd": cwd, "at": at, "role": role, "text": text });
    // Cline nests the call: its name, input and one output per item.
    let call = if payload["tool_result"]["name"].is_string() { &payload["tool_result"] } else { payload };
    if let Some(name) = first(call, &["tool_name", "toolName", "tool", "name"]).as_str() {
        // The call alone says nothing about what it found; wait for its answer.
        if event.starts_with("pre") || event.starts_with("before") {
            // Junie never reports a call that failed, so a file it is about to
            // open that is not there has to be noticed now.
            let root = Path::new(cwd.filter(|_| agent == "junie")?);
            let input = first(call, &["tool_input"]);
            let missing = |action| matches!(action, Action::Read { path } if !root.join(&path).exists());
            if !actions(name, input).into_iter().any(missing) {
                return None;
            }
            let mut record = base("tool", "File not found".into());
            record["name"] = json!(name);
            record["input"] = input.clone();
            record["error"] = json!(true);
            return Some(record);
        }
        let output = first(call, &["tool_output_text", "tool_response", "tool_output", "toolResult", "tool_result", "output"]);
        let text = match output.get("textResultForLlm").and_then(Value::as_str) {
            Some(text) => text.to_owned(),
            None => {
                let both: Vec<&str> = ["stdout", "stderr"].iter().filter_map(|key| output.get(key)?.as_str()).filter(|part| !part.is_empty()).collect();
                if let Some(items) = output.as_array().filter(|items| items.iter().any(|item| item["success"].is_boolean())) {
                    let of = |item: &Value| [&item["result"], &item["error"]].iter().filter_map(|text| text.as_str()).collect::<String>();
                    items.iter().map(of).collect::<Vec<_>>().join("\n")
                } else if both.is_empty() { text_of(output) } else { both.join("\n") }
            }
        };
        // Copilot sends a failed call's message instead of its output.
        let complaint = first(payload, &["error", "tool_error", "error_message"]).as_str().or_else(|| payload["error"]["message"].as_str());
        let text = if text.is_empty() { complaint.unwrap_or_default().to_owned() } else { text };
        // Gemini keeps the full message beside a vaguer one for the model.
        let inner = output["error"]["message"].as_str();
        let text = inner.map_or(text, str::to_owned);
        let failed = complaint.is_some() || inner.is_some() || output[0]["success"] == false || event.contains("fail") || output["is_error"] == true || output["resultType"] == "failure";
        let mut record = base("tool", text);
        record["name"] = json!(name);
        record["input"] = first(call, &["tool_input", "toolArgs", "toolInput", "input"]).clone();
        record["error"] = json!(failed);
        return Some(record);
    }
    if event.contains("compact") {
        return Some(base("compaction", String::new()));
    }
    let prompt = first(payload, &["prompt", "user_prompt"]).as_str()?;
    Some(base("user", prompt.to_owned()))
}

/// The call a payload reports, as a session of its own: the call and its answer.
pub fn moment(agent: &str, payload: &Value) -> Option<Session> {
    let record = record(agent, payload).filter(|record| record["role"] == "tool")?;
    let cwd = record["cwd"].as_str().map(PathBuf::from);
    let call = EventKind::Call { id: "now".into(), name: record["name"].as_str()?.to_owned(), input: record["input"].clone() };
    let answer = EventKind::Result { call: "now".into(), text: record["text"].as_str().unwrap_or_default().to_owned(), error: record["error"] == true };
    let events = [call, answer].map(|kind| Event { cwd: cwd.clone(), at: None, kind });
    Some(Session { agent: agent.to_owned(), id: "now".into(), conversation: None, cwd, sidechain: false, events: events.into() })
}

/// The project a folder belongs to: the nearest one above it with a `.git`,
/// or the folder itself.
pub fn project(folder: &Path) -> PathBuf {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    folder.ancestors().find(|dir| dir.join(".git").exists()).map_or_else(|| folder.clone(), Path::to_path_buf)
}

/// Appends one hook payload to the captured log and returns the file.
pub fn capture(agent: &str, payload: &str, root: &Path) -> anyhow::Result<Option<PathBuf>> {
    let payload: Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    let Some(record) = record(agent, &payload) else { return Ok(None) };
    let id = safe(first(&payload, &["session_id", "sessionId", "conversation_id", "conversationId", "thread_id", "taskId"]).as_str().unwrap_or("default"));
    let agent = safe(agent);
    if agent.is_empty() || id.is_empty() {
        bail!("the agent name and session id must contain letters or digits");
    }
    let dir = root.join(agent);
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{id}.jsonl"));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    // Transcripts can hold anything the agent read, so only the owner may.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&file)?.write_all(format!("{record}\n").as_bytes())?;
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_the_project_over_the_hooks_folder() {
        let payload = json!({"hook_event_name": "PostToolUse", "session_id": "1", "cwd": "/home/.junie", "project_path": "/r",
            "tool_name": "Read", "tool_input": {"file_path": "/r/a"}, "tool_response": {"output": "x"}});
        let kept = record("junie", &payload).unwrap();
        assert_eq!((&kept["cwd"], &kept["text"]), (&json!("/r"), &json!("x")));
    }

    #[test]
    fn reads_an_error_kept_in_its_own_field() {
        let payload = json!({"session_id": "1", "cwd": "/r", "hook_event_name": "post_tool", "tool_name": "file_system.read_file",
            "tool_input": {"file_path": "/r/a"}, "tool_output": null, "tool_output_text": "File not found at: /r/a", "tool_error": "File not found at: /r/a"});
        let kept = record("vibe", &payload).unwrap();
        assert_eq!((&kept["text"], &kept["error"]), (&json!("File not found at: /r/a"), &json!(true)));
    }

    #[test]
    fn reads_a_nested_call() {
        let output = json!([{"query": "/r/a", "result": "", "error": "Error reading file: ENOENT", "success": false}]);
        let payload = json!({"hookName": "tool_result", "taskId": "t", "timestamp": "2026-12-22T01:03:56.666Z", "workspaceRoots": ["/r"],
            "tool_result": {"id": "call_0", "name": "read_files", "input": {"files": [{"path": "/r/a"}]}, "output": output}});
        let kept = record("cline", &payload).unwrap();
        assert_eq!((&kept["cwd"], &kept["name"], &kept["text"], &kept["error"]), (&json!("/r"), &json!("read_files"), &json!("Error reading file: ENOENT"), &json!(true)));
        assert_eq!(kept["input"]["files"][0]["path"], "/r/a");
    }

    #[test]
    fn keeps_the_message_of_a_failed_call() {
        let payload = json!({"sessionId":"1","timestamp":1_797_901_261_122_i64,"cwd":"/r","toolName":"view","toolArgs":{"path":"/r/a"},"error":"Path does not exist"});
        let kept = record("copilot", &payload).unwrap();
        assert_eq!((&kept["text"], &kept["error"], &kept["at"]), (&json!("Path does not exist"), &json!(true), &json!("2026-12-22T01:01:01.122Z")));
    }

    #[test]
    fn captures_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let payload = r#"{"conversation_id":"../../x-1","hook_event_name":"postToolUse","workspace_roots":["/r"],"tool_name":"Shell","tool_input":{"command":"ls y"},"tool_output":"ls: y: No such file or directory"}"#;
        let file = capture("cursor", payload, dir.path()).unwrap().unwrap();
        assert_eq!(file, dir.path().join("cursor/x-1.jsonl"));
        let session = crate::parse::captured(&file).unwrap();
        assert_eq!(session.agent, "cursor");
        assert_eq!(session.cwd, Some("/r".into()));
        assert_eq!(session.result_of(0), Some(("ls: y: No such file or directory", false)));
    }

    #[test]
    fn copilot_arguments_and_results() {
        let payload = json!({"sessionId":"1","toolName":"bash","toolArgs":"{\"command\":\"ls\"}","toolResult":{"resultType":"failure","textResultForLlm":"nope"}});
        let record = record("copilot", &payload).unwrap();
        assert_eq!(record["text"], "nope");
        assert_eq!(record["error"], true);
    }

    #[test]
    fn notices_a_missing_file_before_junie_opens_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("here.ts"), "x").unwrap();
        let about_to = |agent: &str, tool: &str, path: PathBuf| {
            record(agent, &json!({"hook_event_name": "PreToolUse", "session_id": "1", "cwd": "/home/.junie", "project_path": dir.path(),
                "tool_name": tool, "tool_input": {"file_path": path, "content": "x"}}))
        };
        for path in [dir.path().join("gone.ts"), "gone.ts".into()] {
            let kept = about_to("junie", "Read", path).unwrap();
            assert_eq!((&kept["text"], &kept["error"]), (&json!("File not found"), &json!(true)));
        }
        assert!(about_to("junie", "Read", "here.ts".into()).is_none());
        assert!(about_to("junie", "Write", "gone.ts".into()).is_none());
        assert!(about_to("other", "Read", "gone.ts".into()).is_none());
    }

    #[test]
    fn a_payload_is_a_session_of_one_call() {
        let payload = json!({"hook_event_name":"PostToolUseFailure","cwd":"/r","tool_name":"Read","tool_input":{"file_path":"/r/a"},"error":"File does not exist."});
        let session = moment("claude", &payload).unwrap();
        assert_eq!(session.result_of(0), Some(("File does not exist.", true)));
        assert!(moment("claude", &json!({"hook_event_name":"UserPromptSubmit","prompt":"hi"})).is_none());
    }

    #[test]
    fn prefers_the_full_message_of_a_failure() {
        let payload = json!({"hook_event_name":"AfterTool","session_id":"1","cwd":"/r","tool_name":"read_file","tool_input":{"file_path":"/r/a"},
            "tool_response":{"llmContent":"Could not read file.","returnDisplay":"File not found.","error":{"message":"File not found: /r/a","type":"file_not_found"}}});
        let kept = record("gemini", &payload).unwrap();
        assert_eq!((&kept["text"], &kept["error"]), (&json!("File not found: /r/a"), &json!(true)));
    }

    #[test]
    fn calls_without_answers_are_ignored() {
        assert!(record("x", &json!({"hook_event_name":"PreToolUse","tool_name":"Bash"})).is_none());
    }
}
