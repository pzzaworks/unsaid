//! Transcript formats, each turned into [`Event`]s.

use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::model::{Event, EventKind, Session};

fn str_of<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value.get(key)?.as_str())
}

/// The plain text of a content value: a string, a part, or a list of parts.
pub fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => {
            let texts: Vec<String> = parts.iter().map(text_of).filter(|text| !text.is_empty()).collect();
            texts.join("\n")
        }
        Value::Object(part) => ["text", "output", "stdout", "content", "llmContent", "result", "error"]
            .iter()
            .filter_map(|key| part.get(*key))
            // Crush wraps each part once more.
            .chain(part.get("data").filter(|data| data.is_object()))
            .map(text_of)
            .find(|text| !text.is_empty())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Every JSON line of a file, one at a time: a long session with pictures in
/// it takes hundreds of megabytes when it is held whole. Broken lines are
/// skipped, and a file that can no longer be read ends there.
pub fn records(file: &Path) -> anyhow::Result<impl Iterator<Item = Value>> {
    let reader = std::io::BufReader::with_capacity(1 << 18, std::fs::File::open(file)?);
    Ok(reader.split(b'\n').map_while(Result::ok).filter_map(|line| serde_json::from_slice(&line).ok()))
}

/// An epoch time, in seconds or milliseconds, as the ISO time others log.
pub fn iso(epoch: i64) -> String {
    let millis = if epoch.abs() < 100_000_000_000 { epoch * 1000 } else { epoch };
    let (days, rest) = (millis.div_euclid(86_400_000), millis.rem_euclid(86_400_000));
    // Counting years from March puts the leap day last.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day = shifted.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let part = (5 * of_year + 2) / 153;
    let month = if part < 10 { part + 3 } else { part - 9 };
    let (year, date) = (year + era * 400 + i64::from(month <= 2), of_year - (153 * part + 2) / 5 + 1);
    let seconds = rest / 1000;
    format!("{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}.{:03}Z", seconds / 3600, seconds / 60 % 60, seconds % 60, rest % 1000)
}

struct Log {
    events: Vec<Event>,
    cwd: Option<PathBuf>,
    at: Option<String>,
}

impl Log {
    fn new() -> Self {
        Self { events: Vec::new(), cwd: None, at: None }
    }

    fn push(&mut self, kind: EventKind) {
        if let EventKind::User(text) | EventKind::Notice(text) | EventKind::Agent(text) = &kind
            && text.trim().is_empty()
        {
            return;
        }
        self.events.push(Event { cwd: self.cwd.clone(), at: self.at.clone(), kind });
    }

    fn call(&mut self, id: Option<&str>, name: &str, input: &Value) {
        let id = id.map_or_else(|| format!("call-{}", self.events.len()), str::to_owned);
        self.push(EventKind::Call { id, name: name.to_owned(), input: input.clone() });
    }

    fn answer(&mut self, call: Option<&str>, text: String, error: bool) {
        // Without an id a result answers the last call.
        let call = call.map(str::to_owned).or_else(|| {
            self.events.iter().rev().find_map(|event| match &event.kind {
                EventKind::Call { id, .. } => Some(id.clone()),
                _ => None,
            })
        });
        if let Some(call) = call {
            self.push(EventKind::Result { call, text, error });
        }
    }
}

/// Claude Code: one record per content block, results inside user records.
pub fn claude(file: &Path) -> anyhow::Result<Session> {
    let mut log = Log::new();
    let (mut sidechain, mut conversation) = (false, None);
    let mut places: HashMap<String, usize> = HashMap::new();
    for record in records(file)? {
        if let Some(cwd) = str_of(&record, &["cwd"]) {
            log.cwd = Some(cwd.into());
        }
        log.at = str_of(&record, &["timestamp"]).map(str::to_owned);
        if let Some(id) = str_of(&record, &["uuid"]) {
            places.entry(id.to_owned()).or_insert(log.events.len());
        }
        if record["isSidechain"] == true {
            sidechain = true;
            conversation = conversation.or_else(|| str_of(&record, &["sessionId"]).map(str::to_owned));
        }
        let content = &record["message"]["content"];
        match record["type"].as_str() {
            Some("system") if record["subtype"] == "compact_boundary" => {
                // The last messages stay in the context word for word.
                let kept = record["compactMetadata"]["preservedMessages"]["uuids"].as_array().into_iter().flatten();
                let first = kept.filter_map(|id| places.get(id.as_str()?)).min().copied().unwrap_or(log.events.len());
                log.push(EventKind::Compaction { kept: log.events.len() - first });
            }
            Some("user") => {
                for part in content.as_array().into_iter().flatten() {
                    if part["type"] == "tool_result" {
                        log.answer(part["tool_use_id"].as_str(), text_of(&part["content"]), part["is_error"] == true);
                    }
                }
                // The agent wrote the summary to itself, from what came before it.
                if record["isCompactSummary"] != true {
                    log.push(words(&record, user_text(content)));
                }
            }
            // What is typed while the agent works is logged apart.
            Some("attachment") if record["attachment"]["type"] == "queued_command" => {
                log.push(words(&record["attachment"], text_of(&record["attachment"]["prompt"])));
            }
            // A limit or a lost connection, in the agent's place.
            Some("assistant") if record["isApiErrorMessage"] == true => log.push(EventKind::Notice(user_text(content))),
            Some("assistant") => {
                for part in content.as_array().into_iter().flatten() {
                    match part["type"].as_str() {
                        Some("text") => log.push(EventKind::Agent(text_of(part))),
                        Some("tool_use") => log.call(part["id"].as_str(), part["name"].as_str().unwrap_or_default(), &part["input"]),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Session { conversation, ..finish("claude", file, log, sidechain) })
}

/// Text in the user's place, told apart by who put it there. Newer logs name
/// the origin, older ones only mark what is not for the user to see.
fn words(record: &Value, text: String) -> EventKind {
    // A command of the agent's own, such as `/compact`. What the user wrote after it is theirs.
    if let Some((_, rest)) = text.split_once("<command-name>").filter(|(before, _)| before.trim().is_empty() || before.contains("<command-message>")) {
        let name = rest.split("</command-name>").next().unwrap_or_default().trim_start_matches('/');
        let args = rest.split_once("<command-args>").and_then(|(_, args)| args.split("</command-args>").next()).unwrap_or_default().trim();
        return if args.is_empty() || record["isMeta"] == true { EventKind::Notice(text) } else { EventKind::User(format!("/{name} {args}")) };
    }
    const PROGRAM: [&str; 9] = [
        "<task-notification>",
        "<local-command-stdout>",
        "<local-command-stderr>",
        "<local-command-caveat>",
        "<bash-stdout>",
        "<bash-stderr>",
        "<system-reminder>",
        "[Request interrupted by user",
        "Stop hook feedback:",
    ];
    let other = record["origin"]["kind"].as_str().is_some_and(|kind| kind != "human");
    if other || record["isMeta"] == true || PROGRAM.iter().any(|start| text.trim_start().starts_with(start)) {
        EventKind::Notice(text)
    } else {
        EventKind::User(text)
    }
}

/// Codex sends its own notes as the user or the developer. The instruction
/// files it sends the same way are the user's words.
fn codex_words(role: &Value, text: String) -> EventKind {
    const PROGRAM: [&str; 5] = ["<environment_context>", "<turn_aborted>", "<subagent_notification>", "<skill>", "<hook_prompt"];
    if role != "user" || PROGRAM.iter().any(|start| text.trim_start().starts_with(start)) { EventKind::Notice(text) } else { EventKind::User(text) }
}

fn user_text(content: &Value) -> String {
    match content.as_array() {
        Some(parts) => {
            let own = parts.iter().filter(|part| part["type"] != "tool_result" && part.get("functionResponse").is_none());
            own.map(text_of).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n")
        }
        None => text_of(content),
    }
}

/// Codex rollouts: `response_item` records with function calls and outputs.
pub fn codex(file: &Path) -> anyhow::Result<Session> {
    let mut log = Log::new();
    let (mut sidechain, mut conversation) = (false, None);
    for record in records(file)? {
        log.at = str_of(&record, &["timestamp"]).map(str::to_owned);
        let payload = &record["payload"];
        match record["type"].as_str() {
            Some("session_meta") | Some("turn_context") => {
                if let Some(cwd) = str_of(payload, &["cwd"]) {
                    log.cwd = Some(cwd.into());
                }
                sidechain |= payload["source"].is_object() || payload["parent_thread_id"].is_string();
                // A fork repeats the header of its origin after its own.
                let parent = str_of(payload, &["parent_thread_id"]).or_else(|| payload["source"]["subagent"]["thread_spawn"]["parent_thread_id"].as_str());
                conversation = conversation.or_else(|| parent.or_else(|| str_of(payload, &["id"])).map(str::to_owned));
            }
            Some("compacted") => log.push(EventKind::Compaction { kept: 0 }),
            Some("response_item") => match payload["type"].as_str() {
                Some("message") if payload["role"] == "assistant" => log.push(EventKind::Agent(text_of(&payload["content"]))),
                Some("message") => log.push(codex_words(&payload["role"], text_of(&payload["content"]))),
                Some("function_call") => log.call(payload["call_id"].as_str(), payload["name"].as_str().unwrap_or_default(), &payload["arguments"]),
                Some("custom_tool_call") => log.call(payload["call_id"].as_str(), payload["name"].as_str().unwrap_or_default(), &payload["input"]),
                Some("local_shell_call") => log.call(payload["call_id"].as_str(), "shell", &payload["action"]),
                Some("function_call_output") | Some("custom_tool_call_output") => {
                    let (text, error) = codex_output(&payload["output"]);
                    log.answer(payload["call_id"].as_str(), text, error);
                }
                _ => {}
            },
            _ => {}
        }
    }
    Ok(Session { conversation, ..finish("codex", file, log, sidechain) })
}

// Shell output comes as text, or as JSON with the exit code beside it.
fn codex_output(output: &Value) -> (String, bool) {
    let raw = text_of(output);
    if let Ok(inner) = serde_json::from_str::<Value>(&raw)
        && inner.get("output").is_some()
    {
        return (text_of(&inner["output"]), inner["metadata"]["exit_code"].as_i64().is_some_and(|code| code != 0));
    }
    let failed = raw.lines().take(6).any(|line| {
        line.strip_prefix("Process exited with code ").or_else(|| line.strip_prefix("Exit code: ")).is_some_and(|code| code.trim() != "0")
    });
    let body = raw.split_once("Output:\n").map(|(_, body)| body.to_owned());
    (body.unwrap_or(raw), failed)
}

/// Message logs in the common shapes: Gemini CLI, Qwen Code, Pi, Kimi Code,
/// goose, Crush, and anything that follows the Anthropic or OpenAI layout.
pub fn messages(agent: &str, file: &Path, records: impl IntoIterator<Item = Value>) -> Session {
    // A record written again under the same id replaces the first copy.
    let mut order: Vec<Value> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for record in records {
        match record["id"].as_str().filter(|id| !id.is_empty()) {
            Some(id) if seen.contains_key(id) => {
                let at = seen[id];
                order[at] = record;
            }
            id => {
                if let Some(id) = id {
                    seen.insert(id.to_owned(), order.len());
                }
                order.push(record);
            }
        }
    }
    let mut log = Log::new();
    for record in &order {
        if let Some(cwd) = str_of(record, &["cwd"]) {
            log.cwd = Some(cwd.into());
        }
        log.at = str_of(record, &["timestamp"]).map(str::to_owned);
        if matches!(record["type"].as_str(), Some("compaction" | "compacted" | "branch_summary")) {
            log.push(EventKind::Compaction { kept: 0 });
            continue;
        }
        let message = if record["message"].is_object() { &record["message"] } else { record };
        let role = str_of(message, &["role"]).or_else(|| str_of(record, &["role", "type"])).unwrap_or_default().to_lowercase();
        let content = ["content", "parts", "text"].iter().find_map(|key| message.get(key)).unwrap_or(&Value::Null);
        if matches!(role.as_str(), "toolresult" | "tool") && !content.as_array().is_some_and(|parts| parts.iter().any(is_result)) {
            let call = str_of(message, &["toolCallId", "tool_call_id"]);
            log.answer(call, text_of(content), message["isError"] == true);
            continue;
        }
        for part in content.as_array().into_iter().flatten() {
            result_part(&mut log, part);
        }
        match role.as_str() {
            "user" | "human" => log.push(EventKind::User(user_text(content))),
            "assistant" | "model" | "gemini" | "ai" | "agent" => {
                let own: Vec<String> = match content.as_array() {
                    Some(parts) => parts.iter().filter(|part| part["text"].is_string() && part["thought"] != true).map(text_of).collect(),
                    None => vec![text_of(content)],
                };
                log.push(EventKind::Agent(own.join("\n")));
                for part in content.as_array().into_iter().flatten() {
                    call_part(&mut log, part);
                }
                for call in message["toolCalls"].as_array().or_else(|| message["tool_calls"].as_array()).into_iter().flatten() {
                    let function = if call["function"].is_object() { &call["function"] } else { call };
                    let input = ["args", "input", "arguments"].iter().find_map(|key| function.get(key)).unwrap_or(&Value::Null);
                    log.call(call["id"].as_str(), function["name"].as_str().unwrap_or_default(), input);
                    if call.get("result").is_some() {
                        let output = &call["result"];
                        let response = output.as_array().and_then(|list| list.first()).map(|first| &first["functionResponse"]["response"]);
                        let text = response.filter(|value| value.is_object()).map_or_else(|| text_of(output), text_of);
                        log.answer(call["id"].as_str(), text, call["status"] == "error");
                    }
                }
            }
            _ => {}
        }
    }
    finish(agent, file, log, false)
}

fn is_result(part: &Value) -> bool {
    matches!(part["type"].as_str(), Some("tool_result" | "toolResponse" | "tool-result")) || part.get("functionResponse").is_some()
}

fn result_part(log: &mut Log, part: &Value) {
    if let Some(response) = part.get("functionResponse") {
        log.answer(response["id"].as_str(), text_of(&response["response"]), response["response"].get("error").is_some());
        return;
    }
    // Crush nests the fields under `data`; goose under `toolResult.value`.
    let data = if part["data"].is_object() { &part["data"] } else { part };
    match part["type"].as_str() {
        Some("tool_result" | "tool-result") => {
            let call = str_of(data, &["tool_use_id", "tool_call_id", "toolCallId"]);
            let body = data.get("content").or_else(|| data.get("output")).unwrap_or(&Value::Null);
            log.answer(call, text_of(body), data["is_error"] == true);
        }
        Some("toolResponse") => {
            let result = &part["toolResult"];
            log.answer(part["id"].as_str(), text_of(&result["value"]), result["status"] == "error" || result["value"]["isError"] == true);
        }
        _ => {}
    }
}

fn call_part(log: &mut Log, part: &Value) {
    if let Some(call) = part.get("functionCall") {
        log.call(call["id"].as_str(), call["name"].as_str().unwrap_or_default(), &call["args"]);
        return;
    }
    let data = if part["data"].is_object() { &part["data"] } else { part };
    match part["type"].as_str() {
        Some("tool_use" | "toolCall" | "tool-call" | "tool_call") => {
            let input = ["input", "arguments", "args"].iter().find_map(|key| data.get(key)).unwrap_or(&Value::Null);
            log.call(str_of(data, &["id", "toolCallId"]), str_of(data, &["name", "toolName"]).unwrap_or_default(), input);
        }
        Some("toolRequest") => {
            let call = &part["toolCall"]["value"];
            log.call(part["id"].as_str(), call["name"].as_str().unwrap_or_default(), &call["arguments"]);
        }
        _ => {}
    }
}

/// Aider's Markdown history: `#### ` lines are the user's, `> ` is output,
/// and edits are SEARCH/REPLACE blocks under the name of their file.
pub fn aider(file: &Path) -> anyhow::Result<Session> {
    enum Side {
        Search,
        Replace,
    }
    let mut log = Log::new();
    log.cwd = file.parent().map(Path::to_path_buf);
    let say = |log: &mut Log, text: &mut String, user: bool| {
        let body = std::mem::take(text);
        log.push(if user { EventKind::User(body) } else { EventKind::Agent(body) });
    };
    let mut text = String::new();
    let mut user = false;
    let mut named = String::new();
    let mut block: Option<(Side, String, String)> = None;
    for line in std::fs::read_to_string(file)?.lines() {
        // Code in a block may look like any of the marks below.
        if let Some((side, old, new)) = &mut block {
            match (&side, line) {
                (Side::Search, "=======") => *side = Side::Replace,
                (Side::Replace, ">>>>>>> REPLACE") => {
                    log.call(None, "edit", &serde_json::json!({ "path": named, "old_string": old, "new_string": new }));
                    block = None;
                }
                (Side::Search, _) => old.extend([line, "\n"]),
                (Side::Replace, _) => new.extend([line, "\n"]),
            }
            continue;
        }
        if line == "<<<<<<< SEARCH" {
            say(&mut log, &mut text, user);
            block = Some((Side::Search, String::new(), String::new()));
            continue;
        }
        let (own, body) = match line.strip_prefix("#### ") {
            Some(body) => (true, body),
            None if line.starts_with('>') || line.starts_with("# aider chat started") => continue,
            None => (false, line),
        };
        if !body.trim().is_empty() && !body.starts_with("```") {
            body.trim().clone_into(&mut named);
        }
        if own != user {
            say(&mut log, &mut text, user);
            user = own;
        }
        text.push_str(body);
        text.push('\n');
    }
    say(&mut log, &mut text, user);
    Ok(finish("aider", file, log, false))
}

/// Opens an agent's database without ever writing to it.
pub fn open_db(file: &Path) -> anyhow::Result<Connection> {
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(std::time::Duration::from_secs(2))?;
    Ok(db)
}

pub fn has_table(db: &Connection, table: &str) -> bool {
    db.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |_| Ok(())).is_ok()
}

/// OpenCode 2 (`session_part`), or OpenCode 1 and Kilo (`part`).
pub fn opencode(agent: &str, file: &Path, id: &str, cwd: Option<PathBuf>) -> anyhow::Result<Session> {
    let db = open_db(file)?;
    let sql = if has_table(&db, "session_part") {
        "SELECT m.type, m.data, p.data, m.time_created FROM session_message m LEFT JOIN session_part p ON p.message_id = m.id \
         WHERE m.session_id = ?1 ORDER BY m.seq, p.ordinal"
    } else {
        "SELECT json_extract(m.data, '$.role'), m.data, p.data, m.time_created FROM message m LEFT JOIN part p ON p.message_id = m.id \
         WHERE m.session_id = ?1 ORDER BY m.time_created, m.id, p.time_created, p.id"
    };
    let mut statement = db.prepare(sql)?;
    let rows = statement.query_map([id], |row| {
        Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, Option<i64>>(3)?))
    })?;
    let mut log = Log::new();
    log.cwd = cwd;
    for row in rows {
        let (role, message, part, at) = row?;
        log.at = at.map(iso);
        let user = role.as_deref() == Some("user");
        if role.as_deref() == Some("compaction") {
            log.push(EventKind::Compaction { kept: 0 });
            continue;
        }
        let Some(part) = part.and_then(|data| serde_json::from_str::<Value>(&data).ok()) else {
            // OpenCode 2 keeps a user's text in the message itself.
            if user && let Ok(message) = serde_json::from_str::<Value>(&message) {
                log.push(EventKind::User(text_of(&message)));
            }
            continue;
        };
        match part["type"].as_str() {
            Some("text") if user => log.push(EventKind::User(text_of(&part))),
            Some("text") => log.push(EventKind::Agent(text_of(&part))),
            Some("compaction") => log.push(EventKind::Compaction { kept: 0 }),
            Some("tool") => {
                let state = &part["state"];
                let id = str_of(&part, &["callID", "id"]);
                log.call(id, str_of(&part, &["name", "tool"]).unwrap_or_default(), &state["input"]);
                let failed = state["status"] == "error" || state["metadata"]["exit"].as_i64().is_some_and(|code| code != 0);
                log.answer(id, text_of(state), failed);
            }
            _ => {}
        }
    }
    let mut session = finish(agent, file, log, false);
    session.id = id.to_owned();
    // The session a subagent worked for, or the one a fork goes on with.
    let origin = |sql: &str| db.query_row(sql, [id], |row| row.get::<_, Option<String>>(0)).ok().flatten();
    session.conversation = origin("SELECT COALESCE(parent_id, fork_session_id) FROM session_v2 WHERE id = ?1").or_else(|| origin("SELECT parent_id FROM session WHERE id = ?1"));
    Ok(session)
}

/// goose (`content_json`) and Crush (`parts`): a `messages` table of part lists.
pub fn message_table(agent: &str, file: &Path, id: &str, cwd: Option<PathBuf>) -> anyhow::Result<Session> {
    let db = open_db(file)?;
    let (column, time, order) = if agent == "goose" { ("content_json", "created_timestamp", "id") } else { ("parts", "created_at", "rowid") };
    let mut statement = db.prepare(&format!("SELECT role, {column}, {time} FROM messages WHERE session_id = ?1 ORDER BY {time}, {order}"))?;
    let rows = statement.query_map([id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<i64>>(2)?)))?;
    let mut list = Vec::new();
    for row in rows {
        let (role, content, at) = row?;
        let content: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
        list.push(serde_json::json!({ "role": role, "content": content, "timestamp": at.map(iso) }));
    }
    let mut session = messages(agent, file, list);
    session.id = id.to_owned();
    session.cwd = cwd;
    Ok(session)
}

/// Kimi Code: a log of context changes, with the folder in the session's state.
pub fn kimi(file: &Path) -> anyhow::Result<Session> {
    // <session>/agents/<agent>/wire.jsonl
    let root = file.ancestors().nth(3).unwrap_or(file);
    let state: Value = std::fs::read_to_string(root.join("state.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let mut log = Log::new();
    log.cwd = str_of(&state, &["cwd"]).map(PathBuf::from);
    for record in records(file)? {
        log.at = record["time"].as_i64().map(iso);
        let (message, event) = (&record["message"], &record["event"]);
        match record["type"].as_str() {
            // The harness adds reminders in the user's name.
            Some("context.append_message") if message["role"] == "user" && message["origin"]["kind"] == "user" => {
                log.push(EventKind::User(text_of(&message["content"])));
            }
            Some("context.apply_compaction") => log.push(EventKind::Compaction { kept: 0 }),
            Some("context.append_loop_event") => match event["type"].as_str() {
                Some("tool.call") => log.call(event["toolCallId"].as_str(), event["name"].as_str().unwrap_or_default(), &event["args"]),
                Some("tool.result") => log.answer(event["toolCallId"].as_str(), text_of(&event["result"]["output"]), event["result"]["isError"] == true),
                Some("content.part") if event["part"]["type"] == "text" => log.push(EventKind::Agent(text_of(&event["part"]["text"]))),
                _ => {}
            },
            _ => {}
        }
    }
    let agent = file.parent().and_then(Path::file_name).unwrap_or_default();
    let mut session = finish("kimi", file, log, agent != "main");
    let conversation = root.file_name().unwrap_or_default().to_string_lossy();
    session.id = format!("{conversation}/{}", agent.to_string_lossy());
    session.conversation = Some(conversation.into_owned());
    Ok(session)
}

/// Grok Build: a chat log, with the folder in the summary beside it.
pub fn grok(file: &Path) -> anyhow::Result<Session> {
    let folder = file.parent().unwrap_or(file);
    let summary: Value = std::fs::read_to_string(folder.join("summary.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let mut log = Log::new();
    log.cwd = str_of(&summary["info"], &["cwd"]).map(PathBuf::from);
    // Records carry no time of their own; the last change is the closest.
    log.at = str_of(&summary, &["updated_at", "created_at"]).map(str::to_owned);
    for record in records(file)? {
        let text = text_of(&record["content"]);
        match record["type"].as_str() {
            // Only what the person typed is wrapped as a query.
            Some("user") => {
                if let Some((_, query)) = text.split_once("<user_query>") {
                    log.push(EventKind::User(query.split("</user_query>").next().unwrap_or_default().trim().to_owned()));
                }
            }
            Some("assistant") => {
                log.push(EventKind::Agent(text));
                for call in record["tool_calls"].as_array().into_iter().flatten() {
                    log.call(call["id"].as_str(), call["name"].as_str().unwrap_or_default(), &call["arguments"]);
                }
            }
            Some("tool_result") => {
                let failed = text.starts_with("Error:") || text.starts_with("User cancelled the execution");
                log.answer(record["tool_call_id"].as_str(), text, failed);
            }
            _ => {}
        }
    }
    let mut session = finish("grok", file, log, false);
    session.id = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Ok(session)
}

/// CodeBuddy Code: one record per message, call and result.
pub fn codebuddy(file: &Path) -> anyhow::Result<Session> {
    let mut log = Log::new();
    for record in records(file)? {
        if let Some(cwd) = str_of(&record, &["cwd"]) {
            log.cwd = Some(cwd.into());
        }
        log.at = record["timestamp"].as_i64().map(iso);
        let call = record["callId"].as_str();
        match record["type"].as_str() {
            Some("message") if record["providerData"]["isCompacted"] == true => log.push(EventKind::Compaction { kept: 0 }),
            Some("message") if record["role"] == "user" => log.push(EventKind::User(text_of(&record["content"]))),
            Some("message") if record["role"] == "assistant" => log.push(EventKind::Agent(text_of(&record["content"]))),
            Some("function_call") => log.call(call, record["name"].as_str().unwrap_or_default(), &record["arguments"]),
            Some("function_call_result") => {
                let text = text_of(&record["output"]);
                let failed = text.starts_with("<tool_use_error>");
                log.answer(call, text, failed);
            }
            _ => {}
        }
    }
    Ok(finish("codebuddy", file, log, false))
}

/// ForgeCode: a whole conversation as one JSON document per row.
pub fn forge(file: &Path, id: &str, cwd: Option<PathBuf>) -> anyhow::Result<Session> {
    let db = open_db(file)?;
    let sql = "SELECT context, COALESCE(updated_at, created_at) FROM conversations WHERE conversation_id = ?1";
    let (context, at): (String, Option<String>) = db.query_row(sql, [id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let context: Value = serde_json::from_str(&context)?;
    let mut log = Log::new();
    log.cwd = cwd;
    log.at = at.map(|time| time.replacen(' ', "T", 1) + "Z");
    for message in context["messages"].as_array().into_iter().flatten() {
        let (said, result) = (&message["message"]["text"], &message["message"]["tool"]);
        match said["role"].as_str() {
            // The raw text is what was typed, before the task template.
            Some("User") => log.push(EventKind::User(str_of(&said["raw_content"], &["Text"]).unwrap_or_default().to_owned())),
            Some("Assistant") => {
                log.push(EventKind::Agent(text_of(&said["content"])));
                for call in said["tool_calls"].as_array().into_iter().flatten() {
                    log.call(call["call_id"].as_str(), call["name"].as_str().unwrap_or_default(), &call["arguments"]);
                }
            }
            _ => {}
        }
        if result.is_object() {
            log.answer(result["call_id"].as_str(), text_of(&result["output"]["values"]), result["output"]["is_error"] == true);
        }
    }
    let mut session = finish("forgecode", file, log, false);
    session.id = id.to_owned();
    Ok(session)
}

/// Cline: one JSON file per session, its folder in another beside it.
pub fn cline(file: &Path) -> anyhow::Result<Session> {
    let read = |path: &Path| anyhow::Ok(serde_json::from_slice::<Value>(&std::fs::read(path)?)?);
    let mut log = read(file)?;
    let mut list = log["messages"].as_array_mut().map(std::mem::take).unwrap_or_default();
    for message in &mut list {
        message["timestamp"] = message["ts"].as_i64().map(iso).into();
    }
    let mut session = messages("cline", file, list);
    session.id = str_of(&log, &["sessionId"]).unwrap_or(&session.id).to_owned();
    // The folder is kept beside the messages, in `<id>.json`.
    let about = file.to_string_lossy().replace(".messages.json", ".json");
    session.cwd = read(Path::new(&about)).ok().and_then(|about| str_of(&about, &["cwd", "workspace_root"]).map(PathBuf::from));
    Ok(session)
}

/// The log `hook` writes: one flat record per event.
pub fn captured(file: &Path) -> anyhow::Result<Session> {
    let mut log = Log::new();
    let mut agent = String::from("unknown");
    let mut last: Option<Value> = None;
    for record in records(file)? {
        // Two tools may each have recorded the same event.
        let mut bare = record.clone();
        bare.as_object_mut().map(|bare| bare.remove("at"));
        if last.as_ref() == Some(&bare) {
            continue;
        }
        last = Some(bare);
        if let Some(name) = str_of(&record, &["agent"]) {
            agent = name.to_owned();
        }
        if let Some(cwd) = str_of(&record, &["cwd"]) {
            log.cwd = Some(cwd.into());
        }
        log.at = str_of(&record, &["at"]).map(str::to_owned);
        let text = str_of(&record, &["text"]).unwrap_or_default().to_owned();
        match record["role"].as_str() {
            Some("user") => log.push(EventKind::User(text)),
            Some("agent") => log.push(EventKind::Agent(text)),
            Some("compaction") => log.push(EventKind::Compaction { kept: 0 }),
            Some("tool") => {
                log.call(None, record["name"].as_str().unwrap_or_default(), &record["input"]);
                log.answer(None, text, record["error"] == true);
            }
            _ => {}
        }
    }
    Ok(finish(&agent, file, log, false))
}

fn finish(agent: &str, file: &Path, log: Log, sidechain: bool) -> Session {
    let cwd = log.events.iter().find_map(|event| event.cwd.clone()).or(log.cwd);
    let id = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    Session { agent: agent.to_owned(), conversation: None, id, cwd, sidechain, events: log.events }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kinds(session: &Session) -> Vec<String> {
        let short = |event: &Event| match &event.kind {
            EventKind::User(text) => format!("user:{text}"),
            EventKind::Notice(text) => format!("notice:{text}"),
            EventKind::Agent(text) => format!("agent:{text}"),
            EventKind::Call { name, .. } => format!("call:{name}"),
            EventKind::Result { text, error, .. } => format!("result:{text}:{error}"),
            EventKind::Compaction { .. } => "compaction".into(),
        };
        session.events.iter().map(short).collect()
    }

    fn write(lines: &[Value]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(file.path(), text.join("\n")).unwrap();
        file
    }

    #[test]
    fn cline_keeps_its_folder_beside_the_messages() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("1.messages.json");
        let log = json!({"sessionId": "1", "messages": [
            {"id": "a", "role": "user", "ts": 1_797_966_891_572_i64, "content": [{"type": "text", "text": "use zod"}]},
            {"id": "b", "role": "assistant", "content": [{"type": "tool_use", "id": "c", "name": "read_files", "input": {"files": [{"path": "a"}]}}]},
            {"id": "d", "role": "user", "content": [{"type": "tool_result", "tool_use_id": "c", "content": [{"query": "a", "result": "", "error": "ENOENT", "success": false}]}]},
        ]});
        std::fs::write(&file, log.to_string()).unwrap();
        std::fs::write(dir.path().join("1.json"), r#"{"cwd": "/r"}"#).unwrap();
        let session = cline(&file).unwrap();
        assert_eq!((session.id.as_str(), session.cwd.as_deref()), ("1", Some(Path::new("/r"))));
        assert_eq!(kinds(&session), ["user:use zod", "call:read_files", "result:ENOENT:false"]);
        assert_eq!(session.events[0].at.as_deref(), Some("2026-12-22T19:14:51.572Z"));
    }

    #[test]
    fn reads_claude() {
        let file = write(&[
            json!({"type":"user","cwd":"/r","message":{"role":"user","content":"go"}}),
            json!({"type":"assistant","cwd":"/r","message":{"content":[{"type":"text","text":"ok"},{"type":"tool_use","id":"1","name":"Read","input":{"file_path":"a"}}]}}),
            json!({"type":"user","cwd":"/r","message":{"content":[{"type":"tool_result","tool_use_id":"1","is_error":true,"content":"File does not exist."}]}}),
            json!({"type":"system","subtype":"compact_boundary"}),
        ]);
        let session = claude(file.path()).unwrap();
        assert_eq!(kinds(&session), ["user:go", "agent:ok", "call:Read", "result:File does not exist.:true", "compaction"]);
        assert_eq!(session.result_of(2), Some(("File does not exist.", true)));
    }

    #[test]
    fn a_compaction_knows_how_much_it_kept() {
        let says = |id: &str| json!({"type":"assistant","uuid":id,"message":{"content":[{"type":"text","text":id}]}});
        let boundary = |kept: &[&str]| json!({"type":"system","subtype":"compact_boundary","compactMetadata":{"preservedMessages":{"uuids":kept}}});
        let file = write(&[says("a"), says("b"), says("c"), boundary(&["b", "c"]), says("d"), boundary(&["c", "d"]), says("e"), boundary(&["gone"])]);
        let session = claude(file.path()).unwrap();
        let kept: Vec<usize> = session.events.iter().filter_map(|event| if let EventKind::Compaction { kept } = event.kind { Some(kept) } else { None }).collect();
        // The first boundary itself lies between the messages the second one kept.
        assert_eq!(kept, [2, 3, 0]);
    }

    #[test]
    fn only_what_a_person_typed_is_the_users() {
        let user = |more: Value, text: &str| {
            let mut record = json!({"type":"user","cwd":"/r","message":{"role":"user","content":text}});
            record.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            record
        };
        let queued = |kind: &str, prompt: Value| json!({"type":"attachment","attachment":{"type":"queued_command","origin":{"kind":kind},"prompt":prompt}});
        let file = write(&[
            user(json!({}), "old log"),
            user(json!({"origin":{"kind":"human"}}), "typed"),
            user(json!({"origin":{"kind":"task-notification"}}), "done"),
            user(json!({"isMeta":true}), "a skill"),
            user(json!({"isCompactSummary":true}), "summary"),
            user(json!({}), "<local-command-stdout>ok</local-command-stdout>"),
            user(json!({}), "<command-name>/review</command-name><command-args>max 5</command-args>"),
            queued("human", json!("while you work")),
            queued("human", json!([{"type":"text","text":"with a picture"},{"type":"image","source":{}}])),
            queued("peer", json!("from another agent")),
            json!({"type":"attachment","attachment":{"type":"date"}}),
        ]);
        assert_eq!(
            kinds(&claude(file.path()).unwrap()),
            [
                "user:old log",
                "user:typed",
                "notice:done",
                "notice:a skill",
                "notice:<local-command-stdout>ok</local-command-stdout>",
                "user:/review max 5",
                "user:while you work",
                "user:with a picture",
                "notice:from another agent",
            ]
        );
        let said = |role: &str, text: &str| json!({"type":"response_item","payload":{"type":"message","role":role,"content":[{"type":"input_text","text":text}]}});
        let file = write(&[said("developer", "rules"), said("user", "<environment_context>x</environment_context>"), said("user", "# AGENTS.md instructions"), said("user", "go")]);
        assert_eq!(kinds(&codex(file.path()).unwrap()), ["notice:rules", "notice:<environment_context>x</environment_context>", "user:# AGENTS.md instructions", "user:go"]);
    }

    #[test]
    fn a_subagent_belongs_to_the_conversation_it_worked_for() {
        let of = |read: fn(&Path) -> anyhow::Result<Session>, lines: &[Value]| {
            let session = read(write(lines).path()).unwrap();
            (session.conversation().to_owned(), session.sidechain)
        };
        let said = |side: bool| json!({"type":"user","sessionId":"one","isSidechain":side,"cwd":"/r","message":{"role":"user","content":"go"}});
        assert_eq!(of(claude, &[said(true)]), ("one".into(), true));
        let main = write(&[said(false)]);
        assert_eq!(claude(main.path()).unwrap().conversation(), main.path().file_stem().unwrap(), "a conversation is its own");
        let meta = |payload: Value| json!({"type":"session_meta","payload":payload});
        assert_eq!(of(codex, &[meta(json!({"id":"one","cwd":"/r"})), meta(json!({"id":"origin","cwd":"/r"}))]), ("one".into(), false));
        let spawned = json!({"id":"two","cwd":"/r","source":{"subagent":{"thread_spawn":{"parent_thread_id":"one"}}}});
        assert_eq!(of(codex, &[meta(spawned)]), ("one".into(), true));
    }

    #[test]
    fn writes_epochs_as_iso() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00.000Z");
        assert_eq!(iso(1_797_901_174_276), "2026-12-22T00:59:34.276Z");
    }

    #[test]
    fn reads_kimi() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("session_1/agents/main");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(dir.path().join("session_1/state.json"), r#"{"cwd":"/r"}"#).unwrap();
        let event = |event: Value| json!({"type":"context.append_loop_event","agentId":"main","event":event,"time":1_797_901_174_276_i64});
        let said = |text: &str, kind: &str| json!({"type":"context.append_message","message":{"role":"user","content":[{"type":"text","text":text}],"origin":{"kind":kind}}});
        let lines = [
            said("go", "user"),
            said("<system-reminder>", "injection"),
            event(json!({"type":"tool.call","toolCallId":"1","name":"Read","args":{"path":"/r/a"}})),
            event(json!({"type":"tool.result","toolCallId":"1","result":{"output":"\"/r/a\" does not exist.","isError":true}})),
            event(json!({"type":"content.part","part":{"type":"text","text":"ok"}})),
            json!({"type":"context.apply_compaction"}),
        ];
        std::fs::write(folder.join("wire.jsonl"), lines.map(|line| line.to_string()).join("\n")).unwrap();
        let session = kimi(&folder.join("wire.jsonl")).unwrap();
        assert_eq!(kinds(&session), ["user:go", "call:Read", "result:\"/r/a\" does not exist.:true", "agent:ok", "compaction"]);
        assert_eq!((session.id.as_str(), session.cwd.as_deref(), session.sidechain), ("session_1/main", Some(Path::new("/r")), false));
        assert_eq!(session.events[1].at.as_deref(), Some("2026-12-22T00:59:34.276Z"));
    }

    #[test]
    fn reads_forge() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let db = rusqlite::Connection::open(file.path()).unwrap();
        db.execute_batch("CREATE TABLE conversations (conversation_id TEXT, context TEXT, created_at TEXT, updated_at TEXT)").unwrap();
        let context = json!({"messages": [
            {"message":{"text":{"role":"System","content":"<current_working_directory>/r</current_working_directory>"}}},
            {"message":{"text":{"role":"User","content":"<task>go</task>","raw_content":{"Text":"go"}}}},
            {"message":{"text":{"role":"Assistant","content":"","tool_calls":[{"name":"read","call_id":"1","arguments":{"file_path":"/r/a"}}]}}},
            {"message":{"tool":{"name":"read","call_id":"1","output":{"is_error":true,"values":[{"text":"No such file or directory"}]}}}},
            {"message":{"text":{"role":"Assistant","content":"ok"}}},
        ]});
        db.execute("INSERT INTO conversations VALUES ('1', ?1, '2026-12-22 01:05:54.4', NULL)", [context.to_string()]).unwrap();
        let session = forge(file.path(), "1", None).unwrap();
        assert_eq!(kinds(&session), ["user:go", "call:read", "result:No such file or directory:true", "agent:ok"]);
        assert_eq!(session.events[0].at.as_deref(), Some("2026-12-22T01:05:54.4Z"));
    }

    #[test]
    fn reads_aider_edits() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let history = "#### go\n\nSure.\n\nsrc/a.js\n```\n<<<<<<< SEARCH\nold\n=======\n> new\n>>>>>>> REPLACE\n```\n\n> Applied edit to src/a.js\n";
        std::fs::write(file.path(), history).unwrap();
        let session = aider(file.path()).unwrap();
        let edit = session.events.iter().find_map(|event| match &event.kind {
            EventKind::Call { name, input, .. } => Some((name.as_str(), input.clone())),
            _ => None,
        });
        assert_eq!(edit, Some(("edit", json!({"path": "src/a.js", "old_string": "old\n", "new_string": "> new\n"}))));
    }

    #[test]
    fn reads_grok() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("summary.json"), r#"{"info":{"cwd":"/r"},"updated_at":"2026-12-22T01:06:02Z"}"#).unwrap();
        let lines = [
            json!({"type":"user","content":[{"type":"text","text":"<system-reminder>skills</system-reminder>"}]}),
            json!({"type":"user","content":[{"type":"text","text":"<user_query>\ngo\n</user_query>"}]}),
            json!({"type":"assistant","content":"","tool_calls":[{"id":"1","name":"read_file","arguments":"{\"target_file\":\"/r/a\"}"}]}),
            json!({"type":"tool_result","tool_call_id":"1","content":"Error: /r/a does not exist."}),
            json!({"type":"assistant","content":"ok"}),
        ];
        std::fs::write(dir.path().join("chat_history.jsonl"), lines.map(|line| line.to_string()).join("\n")).unwrap();
        let session = grok(&dir.path().join("chat_history.jsonl")).unwrap();
        assert_eq!(kinds(&session), ["user:go", "call:read_file", "result:Error: /r/a does not exist.:true", "agent:ok"]);
        assert_eq!(session.cwd.as_deref(), Some(Path::new("/r")));
    }

    #[test]
    fn reads_codebuddy() {
        let file = write(&[
            json!({"type":"message","role":"user","timestamp":0,"cwd":"/r","content":[{"type":"input_text","text":"go"}]}),
            json!({"type":"function_call","callId":"1","name":"Read","arguments":"{\"file_path\":\"a\"}"}),
            json!({"type":"function_call_result","callId":"1","name":"Read","output":{"type":"text","text":"<tool_use_error>File does not exist.</tool_use_error>"}}),
            json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}),
            json!({"type":"message","role":"user","content":"summary","providerData":{"isCompacted":true}}),
        ]);
        let session = codebuddy(file.path()).unwrap();
        let missing = "result:<tool_use_error>File does not exist.</tool_use_error>:true";
        assert_eq!(kinds(&session), ["user:go", "call:Read", missing, "agent:ok", "compaction"]);
    }

    #[test]
    fn reads_codex() {
        let file = write(&[
            json!({"type":"session_meta","payload":{"id":"x","cwd":"/r"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"go"}]}}),
            json!({"type":"response_item","payload":{"type":"function_call","call_id":"c","name":"shell","arguments":"{\"command\":[\"bash\",\"-lc\",\"ls x\"]}"}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"c","output":"{\"output\":\"ls: x: No such file or directory\",\"metadata\":{\"exit_code\":1}}"}}),
        ]);
        let session = codex(file.path()).unwrap();
        assert_eq!(kinds(&session), ["user:go", "call:shell", "result:ls: x: No such file or directory:true"]);
        assert_eq!(session.cwd, Some("/r".into()));
    }

    #[test]
    fn reads_the_common_message_shapes() {
        let path = Path::new("s.jsonl");
        let gemini = messages("gemini", path, vec![
            json!({"id":"1","type":"user","content":[{"text":"go"}]}),
            json!({"id":"2","type":"gemini","content":"ok","toolCalls":[{"id":"t","name":"read_file","args":{"file_path":"a"},"status":"error","result":[{"functionResponse":{"response":{"error":"missing"}}}]}]}),
        ]);
        assert_eq!(kinds(&gemini), ["user:go", "agent:ok", "call:read_file", "result:missing:true"]);
        let pi = messages("pi", path, vec![
            json!({"type":"message","id":"a","message":{"role":"assistant","content":[{"type":"toolCall","id":"t","name":"bash","arguments":{"command":"ls"}}]}}),
            json!({"type":"message","id":"b","message":{"role":"toolResult","toolCallId":"t","isError":false,"content":[{"type":"text","text":"a.rs"}]}}),
        ]);
        assert_eq!(kinds(&pi), ["call:bash", "result:a.rs:false"]);
        let goose = messages("goose", path, vec![
            json!({"role":"assistant","content":[{"type":"toolRequest","id":"t","toolCall":{"value":{"name":"developer__shell","arguments":{"command":"ls"}}}}]}),
            json!({"role":"user","content":[{"type":"toolResponse","id":"t","toolResult":{"status":"success","value":{"content":[{"type":"text","text":"a.rs"}]}}}]}),
        ]);
        assert_eq!(kinds(&goose), ["call:developer__shell", "result:a.rs:false"]);
        let crush = messages("crush", path, vec![
            json!({"role":"user","content":[{"type":"text","data":{"text":"use zod"}}]}),
            json!({"role":"assistant","content":[{"type":"tool_call","data":{"id":"t","name":"view","input":"{\"file_path\":\"a\"}"}}]}),
            json!({"role":"tool","content":[{"type":"tool_result","data":{"tool_call_id":"t","content":"file not found","is_error":true}}]}),
        ]);
        assert_eq!(kinds(&crush), ["user:use zod", "call:view", "result:file not found:true"]);
        let qwen = messages("qwen", path, vec![
            json!({"type":"assistant","message":{"role":"model","parts":[{"functionCall":{"id":"t","name":"glob","args":{"pattern":"*.x"}}}]}}),
            json!({"type":"tool_result","message":{"role":"user","parts":[{"functionResponse":{"id":"t","response":{"output":"No files found"}}}]}}),
        ]);
        assert_eq!(kinds(&qwen), ["call:glob", "result:No files found:false"]);
    }
}
