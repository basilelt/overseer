use serde_json::Value;

// What Claude Code writes in the transcript of an agent team's member that nobody touched. A shape
// missing here can come from the user, so it keeps the session listed.
const RECORDS: &[&str] = &[
    "ai-title",
    "assistant",
    "atis-latch",
    "call-started",
    "cost-state",
    "file-history-delta",
    "file-history-snapshot",
    "frame-link",
    "mode",
    "permission-mode",
    "pr-link",
    "session-owner",
    "tools-used",
];
const SYSTEM: &[&str] = &[
    "api_error",
    "informational",
    "stop_hook_summary",
    "turn_duration",
];
const ATTACHMENTS: &[&str] = &[
    "advisor_tool",
    "agent_listing_delta",
    "auto_mode",
    "command_permissions",
    "compact_file_reference",
    "credential_org",
    "critical_system_reminder",
    "date",
    "deferred_tools_delta",
    "deferred_tools_record",
    "diagnostics",
    "edited_text_file",
    "environment",
    "instructions",
    "invoked_skills",
    "mcp_instructions_delta",
    "model",
    "nested_memory",
    "plan_file_reference",
    "prompt_snapshot",
    "remote_session_change",
    "session_context",
    "silent_turn_reminder",
    "skill_listing",
    "task_status",
    "team_context",
    "thinking_drop",
];
const MESSAGES: &[&str] = &[
    "teammate-message",
    "agent-message",
    "cross-session-message",
    "task-notification",
    "system-reminder",
];
const META: &[&str] = &["Base directory for this skill: ", "[Image: "];
const USER_ANSWERS: &[&str] = &[
    "Permission for this tool use was denied",
    "The user ",
    "User ",
    "Your question",
];
const USER_MARKS: &[&str] = &["feedbackTyped", "holdsPersonsWords", "userFeedback"];

fn messages(text: &str) -> bool {
    let mut rest = text.trim();
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let after = MESSAGES.iter().find_map(|tag| {
            let body = rest.strip_prefix('<')?.strip_prefix(tag)?;
            if !body.starts_with(['>', ' ', '\n']) {
                return None;
            }
            body.split_once(&format!("</{tag}>")).map(|(_, r)| r)
        });
        let Some(after) = after else {
            return false;
        };
        rest = after.trim_start();
    }
    true
}

fn machine_origin(origin: &Value) -> bool {
    origin.is_null()
        || origin["kind"]
            .as_str()
            .is_some_and(|k| ["auto-continuation", "peer", "task-notification"].contains(&k))
}

fn tool_result(e: &Value, block: &Value) -> bool {
    let denied_by_user = match &e["toolDenialKind"] {
        Value::Null => false,
        kind => !kind
            .as_str()
            .is_some_and(|k| k.starts_with("automode-") || k == "permission-rule"),
    };
    let answered = denied_by_user
        || !e["toolUseResult"]["answers"].is_null()
        || USER_MARKS.iter().any(|m| !e[*m].is_null());
    let text = block["content"]
        .as_str()
        .or_else(|| block["content"][0]["text"].as_str())
        .unwrap_or_default();
    !answered && !USER_ANSWERS.iter().any(|a| text.starts_with(a)) && !text.contains("user said:")
}

fn turn(e: &Value) -> bool {
    if !machine_origin(&e["origin"])
        || !(e["promptSource"].is_null() || e["promptSource"] == "system")
    {
        return false;
    }
    if e["isSidechain"] == true || e["isCompactSummary"] == true {
        return true;
    }
    let meta = e["isMeta"] == true;
    let from_tool = meta && !e["sourceToolUseID"].is_null();
    let said = |t: &str| {
        messages(t) || meta && (!e["origin"].is_null() || META.iter().any(|m| t.starts_with(m)))
    };
    match &e["message"]["content"] {
        Value::String(t) => from_tool || said(t),
        Value::Array(blocks) => {
            !blocks.is_empty()
                && blocks.iter().all(|b| match b["type"].as_str() {
                    Some("tool_result") => tool_result(e, b),
                    Some("text") => from_tool || b["text"].as_str().is_some_and(said),
                    _ => from_tool,
                })
        }
        _ => false,
    }
}

fn queued(a: &Value) -> bool {
    if !machine_origin(&a["origin"]) {
        return false;
    }
    match &a["prompt"] {
        Value::String(t) => messages(t),
        Value::Array(blocks) => {
            !blocks.is_empty()
                && blocks
                    .iter()
                    .all(|b| b["type"] == "text" && b["text"].as_str().is_some_and(messages))
        }
        _ => false,
    }
}

/// Whether the team or Claude Code itself wrote this entry, and not the user.
pub fn wrote(e: &Value) -> bool {
    let known = |list: &[&str], v: &Value| v.as_str().is_some_and(|s| list.contains(&s));
    let quoted = |v: &Value| v.is_null() || v.as_str().is_some_and(messages);
    match e["type"].as_str() {
        Some("user") => turn(e),
        Some("attachment") => {
            let a = &e["attachment"];
            match a["type"].as_str() {
                Some("queued_command") => queued(a),
                Some(t) if t.starts_with("hook_") => true,
                _ => known(ATTACHMENTS, &a["type"]),
            }
        }
        Some("system") if e["subtype"] == "compact_boundary" => {
            e["compactMetadata"]["trigger"] == "auto"
        }
        Some("system") => known(SYSTEM, &e["subtype"]),
        Some("queue-operation") => match e["operation"].as_str() {
            Some("dequeue") => quoted(&e["content"]),
            Some("enqueue" | "remove") => e["content"].as_str().is_some_and(messages),
            _ => false,
        },
        Some("last-prompt") => quoted(&e["lastPrompt"]),
        Some(t) => t == "api-request" || t.starts_with("api-request-") || RECORDS.contains(&t),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LEAD: &str = "<teammate-message teammate_id=\"team-lead\">\ngo\n</teammate-message>";

    fn user(content: Value) -> Value {
        json!({"type": "user", "entrypoint": "cli", "message": {"role": "user", "content": content}})
    }

    fn with(mut e: Value, extra: Value) -> Value {
        for (k, v) in extra.as_object().unwrap() {
            e[k] = v.clone();
        }
        e
    }

    fn result(text: &str) -> Value {
        user(json!([{"type": "tool_result", "content": text}]))
    }

    fn queued(origin: Value, mode: &str, prompt: Value) -> Value {
        json!({"type": "attachment", "attachment":
            {"type": "queued_command", "commandMode": mode, "origin": origin, "prompt": prompt}})
    }

    #[test]
    fn what_a_member_records_on_its_own_is_the_teams() {
        let task = "<task-notification>\n<task-id>t</task-id>\n</task-notification>";
        let content = json!([{"type": "tool_result", "content": "hi"}]);
        for e in [
            user(json!(LEAD)),
            user(json!([{"type": "text", "text": format!("{LEAD}\n{LEAD}\n")}])),
            with(user(content), json!({"toolUseResult": {"stdout": "hi"}})),
            with(result("no"), json!({"toolDenialKind": "automode-blocked"})),
            with(result("no"), json!({"toolDenialKind": "permission-rule"})),
            with(
                user(json!(task)),
                json!({"origin": {"kind": "task-notification"}, "promptSource": "system"}),
            ),
            with(
                user(json!("Another session says hi")),
                json!({"origin": {"kind": "peer"}, "promptSource": "system", "isMeta": true}),
            ),
            with(
                user(json!("This session is being continued")),
                json!({"isCompactSummary": true}),
            ),
            with(user(json!("explore")), json!({"isSidechain": true})),
            with(
                user(json!([{"type": "text", "text": "skill text"}])),
                json!({"isMeta": true, "sourceToolUseID": "toolu_1"}),
            ),
            with(
                user(json!("[Image: original 1x1]")),
                json!({"isMeta": true}),
            ),
            queued(
                json!({"kind": "task-notification"}),
                "task-notification",
                json!(task),
            ),
            queued(Value::Null, "prompt", json!(LEAD)),
            json!({"type": "attachment", "attachment": {"type": "environment"}}),
            json!({"type": "attachment", "attachment": {"type": "hook_success"}}),
            json!({"type": "queue-operation", "operation": "enqueue", "content": task}),
            json!({"type": "queue-operation", "operation": "dequeue"}),
            json!({"type": "last-prompt", "leafUuid": "u"}),
            json!({"type": "system", "subtype": "turn_duration"}),
            json!({"type": "system", "subtype": "compact_boundary", "compactMetadata": {"trigger": "auto"}}),
            json!({"type": "assistant", "message": {}}),
            json!({"type": "api-request-blob"}),
            json!({"type": "mode"}),
        ] {
            assert!(wrote(&e), "{e}");
        }
    }

    #[test]
    fn anything_the_user_did_or_no_one_knows_is_not_the_teams() {
        let human = json!({"kind": "human"});
        for e in [
            with(
                user(json!("hello")),
                json!({"origin": human, "promptSource": "typed"}),
            ),
            with(user(json!(LEAD)), json!({"origin": human})),
            with(user(json!(LEAD)), json!({"origin": {"kind": "new-kind"}})),
            with(user(json!(LEAD)), json!({"promptSource": "queued"})),
            user(json!("hello")),
            user(json!(format!("{LEAD}\nand also this"))),
            user(json!(
                "<teammate-message teammate_id=\"team-lead\"> unclosed"
            )),
            user(json!("<teammate-messages>x</teammate-messages>")),
            user(json!("<bash-input>ls</bash-input>")),
            user(json!(
                "<bash-stdout>x</bash-stdout><bash-stderr></bash-stderr>"
            )),
            user(json!("<command-name>/model</command-name>")),
            user(json!("<local-command-stdout>ok</local-command-stdout>")),
            with(
                user(json!("<local-command-caveat>c</local-command-caveat>")),
                json!({"isMeta": true}),
            ),
            user(json!([{"type": "text", "text": "[Request interrupted by user]"}])),
            user(json!([{"type": "image"}, {"type": "text", "text": LEAD}])),
            user(json!([])),
            user(Value::Null),
            user(
                json!([{"type": "tool_result", "content": "The user doesn't want to proceed with this tool use."}]),
            ),
            with(
                user(json!([{"type": "tool_result", "content": "answered"}])),
                json!({"toolUseResult": {"answers": {"q": "a"}}}),
            ),
            result("Your questions have been answered: a"),
            result("The user answered: a"),
            result("Permission for this tool use was denied. It is off limits."),
            result("Denied, and the user said: use the other one"),
            with(result("no"), json!({"toolDenialKind": "user-rejected"})),
            with(result("no"), json!({"toolDenialKind": "brand-new"})),
            with(result("no"), json!({"userFeedback": "use the other one"})),
            with(result("no"), json!({"holdsPersonsWords": true})),
            with(result("no"), json!({"feedbackTyped": true})),
            queued(human.clone(), "prompt", json!("steer")),
            queued(
                human.clone(),
                "prompt",
                json!([{"type": "text", "text": "steer"}, {"type": "image"}]),
            ),
            queued(Value::Null, "prompt", json!("steer")),
            queued(Value::Null, "bash", json!("ls")),
            json!({"type": "attachment", "attachment": {"type": "file"}}),
            json!({"type": "attachment", "attachment": {"type": "brand_new"}}),
            json!({"type": "queue-operation", "operation": "enqueue", "content": "steer"}),
            json!({"type": "queue-operation", "operation": "popAll", "content": LEAD}),
            json!({"type": "last-prompt", "lastPrompt": "steer"}),
            json!({"type": "system", "subtype": "local_command"}),
            json!({"type": "system", "subtype": "compact_boundary", "compactMetadata": {"trigger": "manual"}}),
            json!({"type": "custom-title", "customTitle": "mine"}),
            json!({"type": "brand-new"}),
            json!({}),
            Value::Null,
        ] {
            assert!(!wrote(&e), "{e}");
        }
    }
}
