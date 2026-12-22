//! What a hook says back, in the words each agent listens to.

use serde_json::{Value, json};

/// The hook's answer that puts `text` in front of the model.
pub fn reply(agent: &str, payload: &Value, text: &str) -> String {
    match agent {
        "opencode" => text.to_owned(),
        "cursor" => json!({ "additional_context": text }).to_string(),
        "copilot" => json!({ "additionalContext": text }).to_string(),
        // Gemini shows the model only the message of a failed call, so ours has
        // to be part of it. There is no result left that a refusal could hide.
        "gemini" if let Some(message) = payload["tool_response"]["error"]["message"].as_str() => {
            json!({ "decision": "deny", "reason": format!("{message}\n{text}") }).to_string()
        }
        _ => json!({ "hookSpecificOutput": { "hookEventName": payload["hook_event_name"], "additionalContext": text } }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_keeps_the_error_beside_the_hint() {
        let payload = json!({ "hook_event_name": "AfterTool", "tool_response": { "error": { "message": "File not found: a" } } });
        let said: Value = serde_json::from_str(&reply("gemini", &payload, "try b")).unwrap();
        assert_eq!(said["reason"], "File not found: a\ntry b");
        assert!(reply("gemini", &json!({ "hook_event_name": "AfterTool" }), "x").contains("additionalContext"));
    }
}
