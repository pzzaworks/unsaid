use std::path::PathBuf;

use serde_json::Value;

/// One conversation, or one subagent's part of it.
#[derive(Debug, Clone)]
pub struct Session {
    pub agent: String,
    pub id: String,
    pub cwd: Option<PathBuf>,
    /// A subagent's transcript rather than the conversation itself.
    pub sidechain: bool,
    /// The conversation the log says this belongs to: for a subagent, the one
    /// it worked for.
    pub conversation: Option<String>,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone)]
pub struct Event {
    /// The folder the agent stood in, when the log records it per event.
    pub cwd: Option<PathBuf>,
    pub at: Option<String>,
    pub kind: EventKind,
}

#[derive(Debug, Clone)]
pub enum EventKind {
    /// What a person typed. In a subagent's log these are the agent's orders.
    User(String),
    /// What a program put where the user's words go: a finished task's report,
    /// a hook's answer, a reminder. Nobody typed it.
    Notice(String),
    Agent(String),
    Call {
        id: String,
        name: String,
        input: Value,
    },
    Result {
        call: String,
        text: String,
        error: bool,
    },
    /// The context was summarized here. Only the last `kept` events before it
    /// are still there word for word.
    Compaction { kept: usize },
}

impl Session {
    /// The conversation this is a part of; most sessions are their own.
    pub fn conversation(&self) -> &str {
        self.conversation.as_deref().unwrap_or(&self.id)
    }

    /// The result that answers a call, searched after the call's position.
    pub fn result_of(&self, position: usize) -> Option<(&str, bool)> {
        let EventKind::Call { id, .. } = &self.events[position].kind else {
            return None;
        };
        self.events[position + 1..].iter().find_map(|event| match &event.kind {
            EventKind::Result { call, text, error } if call == id => Some((text.as_str(), *error)),
            _ => None,
        })
    }

    /// The folder an event ran in: its own, or the session's.
    pub fn cwd_at(&self, position: usize) -> Option<&PathBuf> {
        self.events[position].cwd.as_ref().or(self.cwd.as_ref())
    }
}
