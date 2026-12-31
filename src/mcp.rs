use crate::util::percent_encode as encode;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub type Call<'a> = dyn FnMut(&str, &str, Option<&Value>) -> Result<(u16, Value), String> + 'a;

const PROTOCOL: &str = "2025-06-18";
use crate::status::AGENT_SETTABLE as AGENT_STATUSES;

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tools(file_tasks: bool) -> Value {
    let s = |d: &str| json!({"type": "string", "description": d});
    let b = |d: &str| json!({"type": "boolean", "description": d});
    let n = |d: &str| json!({"type": "integer", "minimum": 0, "description": d});
    let deps = || {
        json!({"type": "array", "items": {"type": ["string", "integer"]},
               "description": "Task ids or task numbers (#12 or 12) of the same project"})
    };
    let after = || {
        let mut d = deps();
        d["description"] = json!("Task ids or task numbers (#12 or 12) of the same project. It starts only once they are merged or closed: a task in review still blocks it, so do not make it wait for one that you have to await first");
        d
    };
    let tool = |name: &str, description: &str, properties: Value, required: Value| {
        json!({"name": name, "description": description, "inputSchema": {
            "type": "object", "properties": properties, "required": required}})
    };
    json!([
        tool("list_tasks", "List Kanban tasks, optionally filtered by project and status. The project defaults to your own task's project.",
            json!({"project": s("Absolute path of the project's main worktree root"),
                   "status": s(&format!("Status or comma list: {}", crate::status::LIST_FILTER.join(", ")))}),
            json!([])),
        tool("get_task", "Get one task by id.", json!({"id": s("Task id")}), json!(["id"])),
        tool("create_task", &format!("Create a pending task. The project defaults to your own task's project, else the current git repository. A quorum orchestrator's subtasks start on their own.{}",
            if file_tasks { "" } else { " Do not use it for bugs or improvements you find while working, merging or reviewing: fix them yourself in your own task. Create a task only when the user asks for one or a quorum orchestrator splits its work." }),
            json!({"title": s("Task title"), "description": s("Task description"),
                   "agent": s("Agent CLI that runs it (claude, codex, gemini, ...). For a quorum orchestrator, one of its workers (default the first)"),
                   "project": s("Absolute path of the project's main worktree root"),
                   "urgent": b("Needs doing soon"), "important": b("Matters for the project's goals"),
                   "taskType": {"type": "string", "enum": crate::profiles::TASK_TYPES, "description": "Kind of work; picks the agent profile mapped to it"},
                   "dependsOn": deps(),
                   "inheritBranch": b("With exactly one dependency, start from its branch (default true)")}),
            json!(["title"])),
        tool("cast_vote", "Vote on a quorum subtask's result: approve or reject, with a short reason. Reviewers vote on the subtask they review (the default); the orchestrator passes taskId.",
            json!({"taskId": s("Id of the subtask, defaults to the one you review"),
                   "approve": b("true to accept the result, false to reject it"),
                   "reason": s("One or two sentences naming the concrete problems, if any")}),
            json!(["approve", "reason"])),
        tool("set_task_dependencies", "Replace the tasks a task waits on. It does not auto-start until they are all completed. Cycles and self-dependencies are refused.",
            json!({"taskId": s("Task id"), "dependsOn": deps(),
                   "inheritBranch": b("With exactly one dependency, start from its branch (default true)")}),
            json!(["taskId", "dependsOn"])),
        tool("prioritize_task", "Set the Eisenhower flags and the column rank of a task. Cannot change its status.",
            json!({"id": s("Task id"), "urgent": b("Needs doing soon"),
                   "important": b("Matters for the project's goals"),
                   "rank": json!({"type": "number", "description": "Position in its column, lower first"})}),
            json!(["id"])),
        tool("send_message", "Send a message to another task's agent. It is typed into that agent's input as soon as the agent is ready for it (held tells why it waits), else delivered when it starts.",
            json!({"to": s("Id of the recipient task, or of an ACP agent"), "body": s("Message text, at most 8000 characters")}),
            json!(["to", "body"])),
        tool("read_messages", "Read the messages sent to or from a task, oldest first (defaults to your own task).",
            json!({"id": s("Task id, defaults to your own task")}),
            json!([])),
        tool("find_overlaps", "List other running tasks of the project that changed the same files as a task (defaults to your own task).",
            json!({"id": s("Task id, defaults to your own task")}),
            json!([])),
        tool("capture_proof", "Take a screenshot of your running app (a localhost url, for example the dev server) with a headless browser and keep it as visual proof on your task. The reviewer sees it in the review. Capture the screen that shows your change working.",
            json!({"url": s("Localhost url of the page to capture"), "name": s("Short caption, for example the screen or state shown"),
                   "note": s("What the screenshot proves"), "width": n("Viewport width in pixels (default 1280)"),
                   "height": n("Viewport height in pixels (default 800)"), "theme": {"type": "string", "enum": ["light", "dark"]},
                   "waitMs": n("Extra time the page may take to settle, in milliseconds (default 1000)")}),
            json!(["url"])),
        tool("attach_proof", "Keep an image or video file you made yourself (a png, jpg, gif, webp, webm or mp4 of at most 8 MB, for example a test run's screenshot or a screen recording) as visual proof on your task.",
            json!({"path": s("Absolute path of the file, in your worktree or the temporary directory"), "name": s("Short caption"), "note": s("What it proves")}),
            json!(["path"])),
        tool("list_proofs", "List the visual proof kept on a task (defaults to your own task), with a markdown section to paste into a pull request description. Images are embedded in it once the reviewer approved the pull request and the user turned that on.",
            json!({"id": s("Task id, defaults to your own task")}),
            json!([])),
        tool("update_task_progress", "Report progress on a task (defaults to your own task).",
            json!({"id": s("Task id, defaults to your own task"), "done": n("Steps done"),
                   "total": n("Total steps"), "note": s("Short note")}),
            json!(["done", "total"])),
        tool("set_task_status", "Move your own task: in_testing when your work is ready for review, merged once you merged its changes, in_progress when you resume work on it (from review, merged or closed).",
            json!({"id": s("Task id, defaults to your own task"),
                   "status": {"type": "string", "enum": AGENT_STATUSES}}),
            json!(["status"])),
        tool("list_review_comments", "List the code review comment threads on your worktree (Overseer live review). Each thread has an id, path, line range, the commented code and the comments.",
            json!({"status": s("Status or comma list: pending, sent, addressed, resolved (default sent: waiting for you)"),
                   "worktree": s("Absolute worktree path, defaults to your task's worktree, else the current git repository")}),
            json!([])),
        tool("resolve_review_comment", "Mark a review comment thread as addressed once you changed the code, with a one-line note for the reviewer.",
            json!({"id": s("Thread id (rt-…)"), "note": s("One line: what you changed, or why not")}),
            json!(["id", "note"])),
        tool("list_sessions", "List agent sessions (lines), newest first, with their workspace and task. Read only.",
            json!({"project": s("Absolute project path or repo name to filter on"),
                   "sinceDays": n("Only sessions active in the last N days"),
                   "limit": n("At most this many sessions (default 100, max 300)")}),
            json!([])),
        tool("get_session_brief", "Brief of one session: goal, todos, edited files and last message. Read only.",
            json!({"id": s("Line id")}), json!(["id"])),
        tool("list_agents", "List the coding agents (CLIs and providers) installed on this machine that you can delegate to, with their models and effort levels. Agents with acpMode: true can also run as an ACP session (delegate_task with acp: true). Read only.",
            json!({}), json!([])),
        tool("delegate_task", "Hand a piece of work to another agent: it creates a task for the agent you name (any installed CLI or provider, for example claude, codex, gemini, or an ACP-only agent listed with acp: true, which runs as a session in your project's directory and returns an id like acp:<id>), in its own worktree, and starts it at once. Returns the task id; use await_task to wait for its result. Limited in depth and in how many run at once. Use it for work another agent suits better or to run independent work in parallel, not for what you can finish yourself.",
            json!({"title": s("Task title"), "description": s("Everything the agent needs: it does not see your conversation"),
                   "agent": s("Agent CLI that runs it, from list_agents"),
                   "acp": b("Run the agent as an ACP session instead of in a terminal. Only for agents listed with acpMode: true (they have both); ACP-only agents always run as ACP. Default false"),
                   "model": s("Model of that agent, from list_agents (default its own)"),
                   "effort": s("Effort level, from list_agents"),
                   "project": s("Absolute path of the project's main worktree root (default your own task's project)"),
                   "dependsOn": after()}),
            json!(["title", "description", "agent"])),
        tool("await_task", "Wait for a task you delegated to finish (in review, merged, closed or failed to start) and return its status, error, cost and last message (truncated: true when the answer is longer than what is returned; status failed with the reason when an ACP agent failed). blockedBy lists the tasks it waits for before it can start. Gives up after timeoutSeconds and returns done: false; call it again to keep waiting.",
            json!({"id": s("Task id"),
                   "timeoutSeconds": n("How long to wait, 0 to 50 (default 30)")}),
            json!(["id"])),
        tool("cancel_task", "Stop a task you delegated, and everything it delegated. You cannot cancel other tasks.",
            json!({"id": s("Task id")}), json!(["id"])),
        tool("send_session_message", "Send a message to a running agent session of your project that is not one of your tasks (see list_sessions). It is typed into that agent's input; when the agent is not ready for it, you get the reason instead. The session must have a live terminal. An id returned by delegate_task for an ACP agent (acp:<id>) works too.",
            json!({"to": s("Line id of the session"), "body": s("Message text, at most 8000 characters")}),
            json!(["to", "body"])),
        tool("list_projects", "List the git projects known to Overseer. Read only.", json!({}), json!([])),
        tool("list_worktrees", "List a project's worktrees with branch, merged and dirty state. Read only.",
            json!({"project": s("Absolute path of the project's main worktree root")}),
            json!(["project"])),
        tool("list_layout", "List the sidebar layout: workspaces, folders and groups. Read only.", json!({}), json!([])),
        tool("propose_organization", "Record the session configurator's organization plan for the user to review. Only for the session configurator; call it once.",
            json!({"plan": {"type": "object", "description": "Plan version 1: {version, summary, actions, pickUp, reasons}"}}),
            json!(["plan"])),
    ])
}

fn own_origin(call: &mut Call, own: Option<&str>) -> Option<String> {
    let o = own?;
    daemon(call, "GET", &format!("/v1/tasks/{}", encode(o)), None)
        .ok()
        .and_then(|t| t["origin"].as_str().map(str::to_string))
}

fn refuse_configurator(call: &mut Call, own: Option<&str>, what: &str) -> Result<(), String> {
    match own_origin(call, own).as_deref() {
        Some(crate::task_agents::CONFIGURATOR) => {
            Err(format!("the session configurator may not {what}"))
        }
        _ => Ok(()),
    }
}

fn ensure_landed(call: &mut Call, own: &str) -> Result<(), String> {
    let v = daemon(
        call,
        "GET",
        &format!("/v1/tasks/{}/landed", encode(own)),
        None,
    )?;
    if v["landed"] == true {
        return Ok(());
    }
    let branch = v["branch"].as_str().unwrap_or("the task branch");
    let base = v["base"].as_str().unwrap_or("the base branch");
    Err(format!(
        "branch {branch} is not merged into {base} yet: merge it first, then set merged"
    ))
}

fn pick(v: &Value, keys: &[&str]) -> Value {
    let mut o = json!({});
    for k in keys {
        if !v[*k].is_null() {
            o[*k] = v[*k].clone();
        }
    }
    o
}

const NO_TRANSCRIPT: &str = "this CLI keeps no transcript that Overseer can read, so its last message is not here: look at the branch, or ask it to write its answer to a file with send_message.";

fn daemon(
    call: &mut Call,
    method: &str,
    target: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let (status, v) = call(method, target, body)?;
    if status >= 400 {
        let msg = v["error"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string());
        return Err(format!("daemon answered {status}: {msg}"));
    }
    Ok(v)
}

fn tell_acp(call: &mut Call, own: &str, sid: &str, body: &str) -> Result<Value, String> {
    daemon(
        call,
        "POST",
        &format!(
            "/v1/tasks/{}/acp-delegations/{}/message",
            encode(own),
            encode(sid)
        ),
        Some(&json!({"body": body})),
    )
}

/// The tasks this one waits for: a dependency only counts once it is merged or closed, not when it is in review.
fn blocked_by(call: &mut Call, own: Option<&str>, t: &Value) -> Vec<Value> {
    t["dependsOn"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|id| {
            let target = scoped(format!("/v1/tasks/{}", encode(id)), own);
            daemon(call, "GET", &target, None).ok()
        })
        .filter(|d| {
            let status = d["status"].as_str().unwrap_or_default();
            !crate::status::is_done(status) || d["error"] == crate::tasks::CANCELLED
        })
        .map(|d| pick(&d, &["id", "number", "title", "status", "error"]))
        .collect()
}

fn acp_available(call: &mut Call) -> Vec<Value> {
    daemon(call, "GET", "/v1/acp/agents", None)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a["available"] == true)
        .collect()
}

fn git_top() -> Option<String> {
    let o = crate::exec::output_within(
        std::process::Command::new("git").args(["rev-parse", "--show-toplevel"]),
        crate::git::TIMEOUT,
    )
    .ok()
    .filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

fn scoped(target: String, own: Option<&str>) -> String {
    match own {
        Some(o) => {
            let sep = if target.contains('?') { '&' } else { '?' };
            format!("{target}{sep}from={}", encode(o))
        }
        None => target,
    }
}

fn run_tool(name: &str, a: &Value, own: Option<&str>, call: &mut Call) -> Result<Value, String> {
    let s = |k: &str| a[k].as_str().filter(|v| !v.is_empty());
    let id = || {
        s("id")
            .or(own)
            .map(encode)
            .ok_or("no id given and OVERSEER_TASK_ID is not set")
    };
    let get = |call: &mut Call, target: String| daemon(call, "GET", &scoped(target, own), None);
    let patch_task = |call: &mut Call, id: &str, mut body: Value| {
        if let Some(o) = own {
            body["from"] = json!(o);
        }
        daemon(call, "PATCH", &format!("/v1/tasks/{id}"), Some(&body))
    };
    match name {
        "list_tasks" => {
            let own_project = match (s("project"), own) {
                (None, Some(o)) => daemon(call, "GET", &format!("/v1/tasks/{}", encode(o)), None)
                    .ok()
                    .filter(|t| t["origin"] != "configurator")
                    .and_then(|t| t["project"].as_str().map(str::to_string)),
                _ => None,
            };
            let mut q: Vec<String> = ["project", "status"]
                .iter()
                .filter_map(|k| s(k).map(|v| format!("{k}={}", encode(v))))
                .collect();
            if let Some(p) = own_project {
                q.insert(0, format!("project={}", encode(&p)));
            }
            let target = match q.is_empty() {
                true => "/v1/tasks".to_string(),
                false => format!("/v1/tasks?{}", q.join("&")),
            };
            get(call, target)
        }
        "get_task" => {
            let id = s("id").ok_or("id is required")?;
            get(call, format!("/v1/tasks/{}", encode(id)))
        }
        "create_task" | "delegate_task" => {
            let delegating = name == "delegate_task";
            if delegating {
                own.ok_or(
                    "OVERSEER_TASK_ID is not set: only an agent running a task can delegate",
                )?;
                s("agent").ok_or("agent is required: pick one with list_agents")?;
                s("description")
                    .ok_or("description is required: the agent does not see your conversation")?;
            }
            let title = s("title").ok_or("title is required")?;
            if delegating {
                let agent = s("agent").unwrap_or_default();
                let want_acp = a["acp"].as_bool().unwrap_or(false);
                let acp = acp_available(call);
                if want_acp && !acp.iter().any(|e| e["id"] == agent) {
                    return Err(format!(
                        "{agent} has no ACP mode available on this machine: leave acp out to run it in a terminal"
                    ));
                }
                let in_acp = acp
                    .iter()
                    .any(|e| e["id"] == agent && (want_acp || e["agent"].is_null()));
                if in_acp {
                    let own =
                        own.ok_or("OVERSEER_TASK_ID is not set: you have no task of your own")?;
                    let mut body = json!({"agent": agent, "title": title,
                        "description": s("description").unwrap_or("")});
                    if want_acp {
                        body["acp"] = json!(true);
                    }
                    if let Some(p) = s("project") {
                        body["project"] = json!(p);
                    }
                    let v = daemon(
                        call,
                        "POST",
                        &format!("/v1/tasks/{}/acp-delegations", encode(own)),
                        Some(&body),
                    )?;
                    return Ok(
                        json!({"id": format!("acp:{}", v["id"].as_str().unwrap_or_default()),
                        "agent": agent, "state": v["state"], "readOnly": v["readOnly"]}),
                    );
                }
            }
            let own_task = own
                .and_then(|o| daemon(call, "GET", &format!("/v1/tasks/{}", encode(o)), None).ok());
            if own_task
                .as_ref()
                .is_some_and(|t| t["origin"] == "organizer" || t["origin"] == "configurator")
            {
                return Err("the organizer may not create tasks".into());
            }
            let project = match s("project") {
                Some(p) => p.to_string(),
                None => own_task
                    .and_then(|t| t["project"].as_str().map(str::to_string))
                    .or_else(git_top)
                    .ok_or("no project given and none could be inferred")?,
            };
            let mut body = json!({"title": title, "description": s("description").unwrap_or(""),
                              "project": project, "status": crate::status::PENDING});
            for k in ["urgent", "important"] {
                if let Some(v) = a[k].as_bool() {
                    body[k] = json!(v);
                }
            }
            for k in [
                "agent",
                "taskType",
                "dependsOn",
                "inheritBranch",
                "model",
                "effort",
            ] {
                if !a[k].is_null() {
                    body[k] = a[k].clone();
                }
            }
            if delegating {
                body["status"] = json!(crate::status::AUTO);
            }
            if let Some(o) = own {
                body["origin"] = json!(crate::delegation::ORIGIN);
                body["parentId"] = json!(o);
            }
            daemon(call, "POST", "/v1/tasks", Some(&body))
        }
        "cast_vote" => {
            let own = own.ok_or("OVERSEER_TASK_ID is not set: you have no task of your own")?;
            let approve = a["approve"].as_bool().ok_or("approve must be a boolean")?;
            let target = match s("taskId") {
                Some(t) => t.to_string(),
                None => daemon(call, "GET", &format!("/v1/tasks/{}", encode(own)), None)?
                    ["parentId"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or("taskId is required: you do not review a subtask")?,
            };
            let body =
                json!({"from": own, "approve": approve, "reason": s("reason").unwrap_or("")});
            daemon(
                call,
                "POST",
                &format!("/v1/tasks/{}/votes", encode(&target)),
                Some(&body),
            )
        }
        "set_task_dependencies" => {
            refuse_configurator(call, own, "change task dependencies")?;
            let id = s("taskId").map(encode).ok_or("taskId is required")?;
            if !a["dependsOn"].is_array() {
                return Err("dependsOn must be an array of task ids or numbers".into());
            }
            let mut body = json!({"dependsOn": a["dependsOn"]});
            if let Some(v) = a["inheritBranch"].as_bool() {
                body["inheritBranch"] = json!(v);
            }
            patch_task(call, &id, body)
        }
        "prioritize_task" => {
            refuse_configurator(call, own, "prioritize tasks")?;
            let id = s("id").map(encode).ok_or("id is required")?;
            let mut body = json!({});
            for k in ["urgent", "important"] {
                if let Some(v) = a[k].as_bool() {
                    body[k] = json!(v);
                }
            }
            if let Some(r) = a["rank"].as_f64() {
                body["rank"] = json!(r);
            }
            if body.as_object().is_some_and(|o| o.is_empty()) {
                return Err("give at least one of urgent, important, rank".into());
            }
            patch_task(call, &id, body)
        }
        "send_message" => {
            let own = own.ok_or("OVERSEER_TASK_ID is not set: you have no task of your own")?;
            let to = s("to").ok_or("to is required")?;
            let body = s("body").ok_or("body is required")?;
            if let Some(sid) = to.strip_prefix("acp:") {
                return tell_acp(call, own, sid, body);
            }
            daemon(
                call,
                "POST",
                &format!("/v1/tasks/{}/messages", encode(to)),
                Some(&json!({"body": body, "from": own})),
            )
        }
        "read_messages" => {
            let id = id()?;
            get(call, format!("/v1/tasks/{id}/messages")).map(|v| json!({"messages": v}))
        }
        "find_overlaps" => {
            let id = id()?;
            get(call, format!("/v1/tasks/{id}/overlaps")).map(|v| json!({"overlaps": v}))
        }
        "capture_proof" | "attach_proof" => {
            let own = own.ok_or("OVERSEER_TASK_ID is not set: you have no task of your own")?;
            let mut body = json!({});
            for k in ["url", "path", "name", "note", "theme"] {
                if let Some(v) = s(k) {
                    body[k] = json!(v);
                }
            }
            for k in ["width", "height", "waitMs"] {
                if !a[k].is_null() {
                    body[k] = a[k].clone();
                }
            }
            let route = if name == "capture_proof" {
                "/capture"
            } else {
                ""
            };
            daemon(
                call,
                "POST",
                &format!("/v1/tasks/{}/proofs{route}", encode(own)),
                Some(&body),
            )
        }
        "list_proofs" => {
            let id = id()?;
            get(call, format!("/v1/tasks/{id}/proofs?pr=1"))
        }
        "update_task_progress" => {
            let id = id()?;
            let (Some(done), Some(total)) = (a["done"].as_u64(), a["total"].as_u64()) else {
                return Err("done and total must be non-negative integers".into());
            };
            let mut progress = json!({"done": done, "total": total});
            if let Some(note) = s("note") {
                progress["note"] = json!(note);
            }
            patch_task(call, &id, json!({"progress": progress}))
        }
        "set_task_status" => {
            let own = own.ok_or("OVERSEER_TASK_ID is not set: you have no task of your own")?;
            if s("id").is_some_and(|i| i != own) {
                return Err("an agent may only change the status of its own task".into());
            }
            let status = s("status")
                .filter(|x| AGENT_STATUSES.contains(x))
                .ok_or_else(|| {
                    format!(
                        "an agent may only move its task to {}",
                        AGENT_STATUSES.join(", ")
                    )
                })?;
            refuse_configurator(call, Some(own), "change task status")?;
            if status == crate::status::MERGED {
                ensure_landed(call, own)?;
            }
            patch_task(call, &encode(own), json!({"status": status}))
        }
        "list_review_comments" => {
            let wt = match s("worktree") {
                Some(w) => w.to_string(),
                None => own
                    .and_then(|o| {
                        daemon(call, "GET", &format!("/v1/tasks/{}", encode(o)), None).ok()
                    })
                    .and_then(|t| t["worktreePath"].as_str().map(str::to_string))
                    .or_else(git_top)
                    .ok_or("no worktree given and none could be inferred")?,
            };
            let status = s("status").unwrap_or("sent");
            get(
                call,
                format!(
                    "/v1/review/comments?worktree={}&status={}",
                    encode(&wt),
                    encode(status)
                ),
            )
            .map(|v| json!({"threads": v}))
        }
        "resolve_review_comment" => {
            let id = s("id").ok_or("id is required")?;
            let note = s("note").ok_or("note is required")?;
            let mut body = json!({"status": "addressed", "note": note});
            if let Some(o) = own {
                body["from"] = json!(o);
            }
            daemon(
                call,
                "PATCH",
                &format!("/v1/review/comments/{}", encode(id)),
                Some(&body),
            )
        }
        "list_sessions" => {
            let mut q: Vec<String> = s("project")
                .map(|p| format!("project={}", encode(p)))
                .into_iter()
                .collect();
            for k in ["sinceDays", "limit"] {
                if let Some(v) = a[k].as_u64() {
                    q.push(format!("{k}={v}"));
                }
            }
            get(call, format!("/v1/organize/sessions?{}", q.join("&")))
        }
        "get_session_brief" => {
            let id = s("id").ok_or("id is required")?;
            let v = get(call, format!("/v1/lines/{}/activity", encode(id)))?;
            if v["transcript"] == false {
                return Err(format!("no transcript for line {id}"));
            }
            let mut b = pick(&v, &["title", "goal", "lastPrompt", "todos", "editedFiles"]);
            b["id"] = json!(id);
            b["lastMessage"] = v["lastAssistantText"].clone();
            Ok(b)
        }
        "list_agents" => {
            let v = daemon(call, "GET", "/v1/agents", None)?;
            let keep = ["id", "name", "version", "models", "efforts"];
            let mut agents: Vec<Value> = v
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["installed"] == true && a["id"] != "shell")
                .map(|a| pick(a, &keep))
                .collect();
            let acp = acp_available(call);
            for a in agents.iter_mut() {
                if acp.iter().any(|e| e["id"] == a["id"]) {
                    a["acpMode"] = json!(true);
                }
            }
            agents.extend(acp.into_iter().filter(|a| a["agent"].is_null()).map(|a| {
                json!({"id": a["id"], "name": a["name"], "models": [], "efforts": [], "acp": true})
            }));
            Ok(json!({"agents": agents}))
        }
        "await_task" => {
            let id = s("id").ok_or("id is required")?;
            let wait = a["timeoutSeconds"].as_u64().unwrap_or(30).min(50);
            let began = std::time::Instant::now();
            if let Some(sid) = id.strip_prefix("acp:") {
                let own = own.ok_or("OVERSEER_TASK_ID is not set: you have no task of your own")?;
                loop {
                    let v = daemon(
                        call,
                        "GET",
                        &format!("/v1/tasks/{}/acp-delegations/{}", encode(own), encode(sid)),
                        None,
                    )?;
                    if v["done"] == true || began.elapsed().as_secs() >= wait {
                        let mut out = v.clone();
                        out["id"] = json!(id);
                        return Ok(out);
                    }
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
            }
            loop {
                let t = get(call, format!("/v1/tasks/{}", encode(id)))?;
                let status = t["status"].as_str().unwrap_or_default();
                let failed = status == crate::status::PENDING && !t["error"].is_null();
                let done = failed
                    || matches!(
                        status,
                        crate::status::IN_TESTING
                            | crate::status::MERGED
                            | crate::status::COMPLETED
                    );
                if done || began.elapsed().as_secs() >= wait {
                    let mut out = pick(
                        &t,
                        &[
                            "id", "title", "status", "agent", "model", "error", "cost", "branch",
                            "progress",
                        ],
                    );
                    out["done"] = json!(done);
                    if status == crate::status::AUTO {
                        let by = blocked_by(call, own, &t);
                        if !by.is_empty() {
                            out["blockedBy"] = json!(by);
                        }
                    }
                    if let Some(l) = t["lineId"].as_str() {
                        if let Ok(v) =
                            get(call, format!("/v1/lines/{}/activity?reply=full", encode(l)))
                        {
                            let text = [&v["lastReply"], &v["lastAssistantText"]]
                                .into_iter()
                                .find(|t| !t.is_null());
                            out["lastMessage"] = text.cloned().unwrap_or(Value::Null);
                            if v["transcript"] == false {
                                out["lastMessage"] = Value::Null;
                                let keeps = t["agent"]
                                    .as_str()
                                    .and_then(crate::agents::get)
                                    .is_some_and(|a| a.transcript.is_some());
                                out["note"] = json!(match keeps {
                                    true => "it has not written a message that Overseer can read.",
                                    false => NO_TRANSCRIPT,
                                });
                            } else if v["replyCut"] == true {
                                out["truncated"] = json!(true);
                                out["note"] = json!(crate::delegation::cut_note("send_message"));
                            }
                        }
                    }
                    return Ok(out);
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        }
        "cancel_task" => {
            let own = own.ok_or("OVERSEER_TASK_ID is not set: you have no task of your own")?;
            let id = s("id").ok_or("id is required")?;
            if let Some(sid) = id.strip_prefix("acp:") {
                return daemon(
                    call,
                    "POST",
                    &format!(
                        "/v1/tasks/{}/acp-delegations/{}/cancel",
                        encode(own),
                        encode(sid)
                    ),
                    Some(&json!({})),
                );
            }
            daemon(
                call,
                "POST",
                &format!("/v1/tasks/{}/cancel", encode(id)),
                Some(&json!({"from": own})),
            )
        }
        "send_session_message" => {
            let own = own.ok_or("OVERSEER_TASK_ID is not set: you have no task of your own")?;
            let to = s("to").ok_or("to is required")?;
            let body = s("body").ok_or("body is required")?;
            if let Some(sid) = to.strip_prefix("acp:") {
                return tell_acp(call, own, sid, body);
            }
            daemon(
                call,
                "POST",
                &format!("/v1/lines/{}/agent-message", encode(to)),
                Some(&json!({"body": body, "from": own})),
            )
        }
        "list_projects" => {
            get(call, "/v1/organize/projects".into()).map(|v| json!({"projects": v}))
        }
        "list_worktrees" => {
            let p = s("project").ok_or("project is required")?;
            let v = get(call, format!("/v1/projects/{}/worktrees", encode(p)))?;
            let keep = [
                "path",
                "branch",
                "kind",
                "state",
                "merged",
                "dirty",
                "ticketKey",
                "lastActivityAt",
            ];
            Ok(json!({"project": v["project"], "base": v["base"],
                "worktrees": v["worktrees"].as_array().into_iter().flatten()
                    .map(|w| pick(w, &keep)).collect::<Vec<_>>()}))
        }
        "list_layout" => get(call, "/v1/organize/layout".into()),
        "propose_organization" => {
            let own = own
                .ok_or("OVERSEER_TASK_ID is not set: only the session configurator may propose")?;
            if own_origin(call, Some(own)).as_deref() != Some(crate::task_agents::CONFIGURATOR) {
                return Err("propose_organization is only for the session configurator".into());
            }
            if !a["plan"].is_object() {
                return Err("plan must be an object".into());
            }
            let v = daemon(
                call,
                "POST",
                "/v1/organize/proposals",
                Some(&json!({"plan": a["plan"], "taskId": own})),
            )?;
            Ok(json!({"proposalId": v["id"], "status": "pending_review"}))
        }
        _ => unreachable!(),
    }
}

fn call_tool(id: &Value, params: &Value, own: Option<&str>, call: &mut Call) -> Value {
    let name = params["name"].as_str().unwrap_or("");
    let ext = crate::extensions::split_qualified(name);
    if ext.is_none()
        && ![
            "list_tasks",
            "get_task",
            "create_task",
            "cast_vote",
            "set_task_dependencies",
            "prioritize_task",
            "send_message",
            "read_messages",
            "find_overlaps",
            "capture_proof",
            "attach_proof",
            "list_proofs",
            "update_task_progress",
            "set_task_status",
            "list_review_comments",
            "resolve_review_comment",
            "list_sessions",
            "get_session_brief",
            "list_projects",
            "list_worktrees",
            "list_layout",
            "propose_organization",
            "list_agents",
            "delegate_task",
            "await_task",
            "cancel_task",
            "send_session_message",
        ]
        .contains(&name)
    {
        return error(id, -32602, &format!("unknown tool: {name}"));
    }
    let outcome = match ext {
        Some((e, t)) => run_ext_tool(e, t, &params["arguments"], call),
        None => run_tool(name, &params["arguments"], own, call),
    };
    let result = match outcome {
        Ok(v) => {
            let text = serde_json::to_string_pretty(&v).unwrap_or_default();
            let structured = match v {
                Value::Object(_) => v,
                other => json!({"tasks": other}),
            };
            json!({"content": [{"type": "text", "text": text}],
                   "structuredContent": structured, "isError": false})
        }
        Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
    };
    reply(id, result)
}

const ON_FINDINGS_FILE: &str = "When you find a bug or improvement unrelated to your task, create_task it (with urgent and important) instead of fixing it off-scope.";
const ON_FINDINGS_FIX: &str = "When you find a bug or improvement while working, merging or reviewing, fix it yourself in your own task and branch; do not create_task for it unless the user asks you to.";

fn instructions(file_tasks: bool) -> String {
    let findings = if file_tasks {
        ON_FINDINGS_FILE
    } else {
        ON_FINDINGS_FIX
    };
    format!("Overseer Kanban tasks and code review. Read and create tasks (always pending), report progress on your task with update_task_progress, and call set_task_status with in_testing when your work is ready for review, with merged once you merged its changes, and with in_progress when you resume work on it after review, merge or close. When the reviewer sends comments, list_review_comments shows them and resolve_review_comment answers each one once addressed. {findings} Call find_overlaps before large edits and before moving your task to in_testing; if another task touches the same files, send_message its agent to agree who changes what. Overseer also warns you by message when your task moves to in_testing and overlaps another. Messages from other agents arrive in your input prefixed [Overseer]; reply with send_message. To hand work to an agent of another CLI or provider, look at list_agents, then delegate_task it and await_task its result (cancel_task stops it); send_session_message talks to a running session that is not your task. The session configurator reads sessions with list_sessions, get_session_brief, list_projects, list_worktrees and list_layout, and records one plan with propose_organization.")
}

pub const TOOL_NAMES: &[&str] = &[
    "list_tasks",
    "get_task",
    "create_task",
    "cast_vote",
    "set_task_dependencies",
    "prioritize_task",
    "send_message",
    "read_messages",
    "find_overlaps",
    "capture_proof",
    "attach_proof",
    "list_proofs",
    "update_task_progress",
    "set_task_status",
    "list_review_comments",
    "resolve_review_comment",
    "list_sessions",
    "get_session_brief",
    "list_agents",
    "delegate_task",
    "await_task",
    "cancel_task",
    "send_session_message",
    "list_projects",
    "list_worktrees",
    "list_layout",
    "propose_organization",
];

const CAPPED_TOOLS: &[&str] = &[
    "list_tasks",
    "get_task",
    "read_messages",
    "find_overlaps",
    "list_proofs",
    "list_review_comments",
    "list_sessions",
    "get_session_brief",
    "list_agents",
    "await_task",
    "list_projects",
    "list_worktrees",
    "list_layout",
    "update_task_progress",
    "set_task_status",
    "cast_vote",
];

pub fn pre_approved(capped: bool) -> Vec<&'static str> {
    if capped {
        return CAPPED_TOOLS.to_vec();
    }
    TOOL_NAMES.to_vec()
}

fn all_tools(file_tasks: bool, call: &mut Call) -> Value {
    let mut list = tools(file_tasks);
    if let Ok((200, Value::Array(ext))) = call("GET", "/v1/extensions/tools", None) {
        let more = ext.iter().filter_map(|t| {
            Some(
                json!({"name": t["name"].as_str()?, "description": t["description"],
                        "inputSchema": t["inputSchema"]}),
            )
        });
        if let Some(l) = list.as_array_mut() {
            l.extend(more);
        }
    }
    list
}

fn run_ext_tool(ext: &str, tool: &str, args: &Value, call: &mut Call) -> Result<Value, String> {
    let body = json!({"arguments": if args.is_null() { json!({}) } else { args.clone() }});
    let v = daemon(
        call,
        "POST",
        &format!("/v1/extensions/{ext}/tools/{tool}"),
        Some(&body),
    )?;
    Ok(if v.is_object() {
        v
    } else {
        json!({"result": v})
    })
}

fn file_tasks(call: &mut Call) -> bool {
    !matches!(call("GET", "/v1/tasks/agent-tasks", None), Ok((200, v)) if v["enabled"] == false)
}

pub fn handle(msg: &Value, own_task: Option<&str>, call: &mut Call) -> Option<Value> {
    let id = msg.get("id")?;
    let Some(method) = msg["method"].as_str() else {
        if msg.get("result").is_some() || msg.get("error").is_some() {
            return None;
        }
        return Some(error(id, -32600, "invalid request"));
    };
    Some(match method {
        "initialize" => reply(
            id,
            json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "overseer", "version": env!("CARGO_PKG_VERSION")},
                "instructions": instructions(file_tasks(call)),
            }),
        ),
        "ping" => reply(id, json!({})),
        "tools/list" => reply(id, json!({"tools": all_tools(file_tasks(call), call)})),
        "tools/call" => call_tool(id, &msg["params"], own_task, call),
        _ => error(id, -32601, &format!("method not found: {method}")),
    })
}

pub fn serve(input: impl BufRead, mut output: impl Write, own_task: Option<&str>, call: &mut Call) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let out = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg, own_task, call),
            Err(_) => Some(error(&Value::Null, -32700, "parse error")),
        };
        if let Some(out) = out {
            if writeln!(output, "{out}")
                .and_then(|_| output.flush())
                .is_err()
            {
                break;
            }
        }
    }
}

pub fn vote_args(args: &[String]) -> Result<Value, String> {
    let usage = "usage: overseer vote approve|reject <reason> [--task <id>]";
    let mut it = args.iter();
    let approve = match it.next().map(String::as_str) {
        Some("approve") => true,
        Some("reject") => false,
        _ => return Err(usage.into()),
    };
    let (mut reason, mut task) = (vec![], None);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--task" => task = Some(it.next().ok_or(usage)?.clone()),
            _ => reason.push(a.as_str()),
        }
    }
    let mut v = json!({"approve": approve, "reason": reason.join(" ")});
    if let Some(t) = task {
        v["taskId"] = json!(t);
    }
    Ok(v)
}

pub fn cli_vote(args: &[String]) -> std::process::ExitCode {
    let own = std::env::var("OVERSEER_TASK_ID")
        .ok()
        .filter(|s| !s.is_empty());
    let mut call = crate::daemon::call;
    match vote_args(args).and_then(|a| run_tool("cast_vote", &a, own.as_deref(), &mut call)) {
        Ok(t) => {
            println!(
                "vote recorded on task #{}: {}",
                t["number"],
                t["votes"]["outcome"]
                    .as_str()
                    .unwrap_or("waiting for the other voters")
            );
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("overseer vote: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

pub fn tool_args(args: &[String]) -> Result<(String, Value), String> {
    let usage = "usage: overseer tool <name> [<json arguments>]";
    let (name, rest) = args.split_first().ok_or(usage)?;
    let arguments = match rest {
        [] => json!({}),
        [json] => serde_json::from_str::<Value>(json)
            .ok()
            .filter(Value::is_object)
            .ok_or("the arguments must be a JSON object")?,
        _ => return Err(usage.into()),
    };
    Ok((name.clone(), arguments))
}

pub fn cli_tool(args: &[String]) -> std::process::ExitCode {
    let own = std::env::var("OVERSEER_TASK_ID")
        .ok()
        .filter(|s| !s.is_empty());
    let mut call = crate::daemon::call;
    let out = tool_args(args).and_then(|(name, arguments)| {
        let params = json!({"name": name, "arguments": arguments});
        let r = call_tool(&Value::Null, &params, own.as_deref(), &mut call);
        let text = |v: &Value| v["content"][0]["text"].as_str().map(str::to_string);
        match (&r["result"], &r["error"]) {
            (res, _) if res["isError"] == false => Ok(text(res).unwrap_or_default()),
            (res, _) if res["isError"] == true => Err(text(res).unwrap_or_default()),
            (_, e) => Err(e["message"].as_str().unwrap_or("tool failed").to_string()),
        }
    });
    match out {
        Ok(t) => {
            println!("{t}");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("overseer tool: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

pub fn run() -> std::process::ExitCode {
    let own = std::env::var("OVERSEER_TASK_ID")
        .ok()
        .filter(|s| !s.is_empty());
    let mut call = crate::daemon::call;
    serve(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
        own.as_deref(),
        &mut call,
    );
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    type Log = Vec<(String, String, Option<Value>)>;

    fn with_fake(
        msg: Value,
        own: Option<&str>,
        answer: impl Fn(&str, &str) -> (u16, Value),
    ) -> (Option<Value>, Log) {
        let mut log = vec![];
        let mut call = |m: &str, t: &str, b: Option<&Value>| {
            log.push((m.to_string(), t.to_string(), b.cloned()));
            Ok(answer(m, t))
        };
        let out = handle(&msg, own, &mut call);
        (out, log)
    }

    fn tool(name: &str, args: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": name, "arguments": args}})
    }

    fn ok(_: &str, _: &str) -> (u16, Value) {
        (200, json!({"id": "T1", "project": "/p"}))
    }

    #[test]
    fn the_tools_approved_in_advance_are_the_built_in_ones() {
        let built_in = tools(true);
        let names: Vec<&str> = built_in
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, pre_approved(false));
        for t in pre_approved(true) {
            assert!(names.contains(&t), "{t}");
        }
        for t in ["delegate_task", "send_session_message", "create_task"] {
            assert!(!pre_approved(true).contains(&t), "{t}");
        }
    }

    #[test]
    fn initialize_roundtrip() {
        let msg = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                         "params": {"protocolVersion": "2024-11-05", "capabilities": {}}});
        let (out, log) = with_fake(msg, None, ok);
        let out = out.unwrap();
        assert_eq!(out["id"], 0);
        assert_eq!(out["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(out["result"]["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(out["result"]["serverInfo"]["name"], "overseer");
        assert_eq!(log.len(), 1);
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("GET", "/v1/tasks/agent-tasks")
        );
    }

    fn init_and_list(answer: impl Fn(&str, &str) -> (u16, Value) + Copy) -> (String, String) {
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}});
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        let text = with_fake(init, Some("OWN"), answer).0.unwrap()["result"]["instructions"]
            .as_str()
            .unwrap()
            .to_string();
        let tools = with_fake(list, Some("OWN"), answer).0.unwrap()["result"]["tools"].clone();
        let create = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "create_task")
            .unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string();
        (text, create)
    }

    #[test]
    fn agents_file_side_tasks_when_the_switch_is_on() {
        let (text, create) = init_and_list(|_, _| (200, json!({"enabled": true})));
        assert!(
            text.contains("create_task it (with urgent and important)"),
            "{text}"
        );
        assert!(!text.contains("fix it yourself"), "{text}");
        assert!(!create.contains("Do not use it"), "{create}");
    }

    #[test]
    fn agents_fix_findings_themselves_when_the_switch_is_off() {
        let (text, create) = init_and_list(|_, _| (200, json!({"enabled": false})));
        assert!(text.contains("fix it yourself in your own task"), "{text}");
        assert!(!text.contains("create_task it"), "{text}");
        assert!(text.contains("find_overlaps"), "{text}");
        assert!(
            create.contains("Do not use it for bugs or improvements"),
            "{create}"
        );
        assert!(
            create.contains("quorum orchestrator splits its work"),
            "{create}"
        );
    }

    #[test]
    fn agents_keep_filing_side_tasks_when_the_daemon_cannot_answer() {
        let (text, create) = init_and_list(|_, _| (500, json!({"error": "boom"})));
        assert!(text.contains("create_task it"), "{text}");
        assert!(!create.contains("Do not use it"), "{create}");
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}});
        let mut call = |_: &str, _: &str, _: Option<&Value>| Err("daemon down".to_string());
        let out = handle(&init, None, &mut call).unwrap();
        assert!(out["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("create_task it"));
    }

    #[test]
    fn create_task_still_works_with_the_switch_off() {
        let (out, log) = with_fake(
            tool("create_task", json!({"title": "t"})),
            Some("OWN"),
            |m, t| match (m, t) {
                ("GET", "/v1/tasks/agent-tasks") => (200, json!({"enabled": false})),
                ("GET", _) => (200, json!({"id": "OWN", "project": "/p", "origin": "user"})),
                _ => (201, json!({"id": "NEW"})),
            },
        );
        assert_eq!(out.unwrap()["result"]["isError"], false);
        assert_eq!(log.last().unwrap().1, "/v1/tasks");
    }

    #[test]
    fn ping_and_notification() {
        let (out, _) = with_fake(
            json!({"jsonrpc": "2.0", "id": "a", "method": "ping"}),
            None,
            ok,
        );
        assert_eq!(
            out.unwrap(),
            json!({"jsonrpc": "2.0", "id": "a", "result": {}})
        );
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert!(with_fake(note, None, ok).0.is_none());
    }

    #[test]
    fn tools_list_names() {
        let (out, _) = with_fake(
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            None,
            ok,
        );
        let names: Vec<String> = out.unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                assert_eq!(t["inputSchema"]["type"], "object");
                t["name"].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(
            names,
            [
                "list_tasks",
                "get_task",
                "create_task",
                "cast_vote",
                "set_task_dependencies",
                "prioritize_task",
                "send_message",
                "read_messages",
                "find_overlaps",
                "capture_proof",
                "attach_proof",
                "list_proofs",
                "update_task_progress",
                "set_task_status",
                "list_review_comments",
                "resolve_review_comment",
                "list_sessions",
                "get_session_brief",
                "list_agents",
                "delegate_task",
                "await_task",
                "cancel_task",
                "send_session_message",
                "list_projects",
                "list_worktrees",
                "list_layout",
                "propose_organization"
            ]
        );
    }

    #[test]
    fn list_tasks_encodes_query() {
        let (out, log) = with_fake(
            tool(
                "list_tasks",
                json!({"project": "/home/u/my x", "status": "pending,auto"}),
            ),
            None,
            |_, _| (200, json!([])),
        );
        assert_eq!(log[0].0, "GET");
        assert_eq!(
            log[0].1,
            "/v1/tasks?project=%2Fhome%2Fu%2Fmy%20x&status=pending%2Cauto"
        );
        let r = &out.unwrap()["result"];
        assert_eq!(r["isError"], false);
        assert_eq!(r["structuredContent"], json!({"tasks": []}));
        let (_, log) = with_fake(tool("list_tasks", json!({})), None, |_, _| (200, json!([])));
        assert_eq!(log[0].1, "/v1/tasks");
    }

    #[test]
    fn list_tasks_defaults_to_own_project() {
        let answer = |_: &str, t: &str| match t {
            "/v1/tasks/OWN" => (200, json!({"id": "OWN", "project": "/home/u/my x"})),
            _ => (200, json!([])),
        };
        let (_, log) = with_fake(
            tool("list_tasks", json!({"status": "pending"})),
            Some("OWN"),
            answer,
        );
        assert_eq!(log[0].1, "/v1/tasks/OWN");
        assert_eq!(
            log[1].1,
            "/v1/tasks?project=%2Fhome%2Fu%2Fmy%20x&status=pending&from=OWN"
        );
        let (_, log) = with_fake(
            tool("list_tasks", json!({"project": "/other"})),
            Some("OWN"),
            answer,
        );
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].1, "/v1/tasks?project=%2Fother&from=OWN");
    }

    #[test]
    fn list_tasks_lists_every_project_for_the_configurator_or_without_own_task() {
        let (_, log) = with_fake(tool("list_tasks", json!({})), Some("CFG"), |_, t| match t {
            "/v1/tasks/CFG" => (
                200,
                json!({"id": "CFG", "project": "/p", "origin": "configurator"}),
            ),
            _ => (200, json!([])),
        });
        assert_eq!(log[1].1, "/v1/tasks?from=CFG");
        let (_, log) = with_fake(
            tool("list_tasks", json!({})),
            Some("GONE"),
            |_, t| match t {
                "/v1/tasks/GONE" => (404, json!({"error": "no such task"})),
                _ => (200, json!([])),
            },
        );
        assert_eq!(log[1].1, "/v1/tasks?from=GONE");
    }

    #[test]
    fn get_task_maps() {
        let (out, log) = with_fake(tool("get_task", json!({"id": "T9"})), None, ok);
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("GET", "/v1/tasks/T9")
        );
        let r = &out.unwrap()["result"];
        assert_eq!(r["structuredContent"]["id"], "T1");
        assert_eq!(r["content"][0]["type"], "text");
        assert_eq!(
            serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()["id"],
            "T1"
        );
    }

    #[test]
    fn daemon_error_is_tool_error() {
        let (out, _) = with_fake(tool("get_task", json!({"id": "X"})), None, |_, _| {
            (404, json!({"error": "no such task"}))
        });
        let r = &out.unwrap()["result"];
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("no such task"));
    }

    #[test]
    fn create_task_is_pending_with_own_project() {
        let (_, log) = with_fake(
            tool(
                "create_task",
                json!({"title": "t", "description": "d", "status": "auto"}),
            ),
            Some("OWN"),
            ok,
        );
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("GET", "/v1/tasks/OWN")
        );
        assert_eq!(
            (log[1].0.as_str(), log[1].1.as_str()),
            ("POST", "/v1/tasks")
        );
        assert_eq!(
            log[1].2,
            Some(
                json!({"title": "t", "description": "d", "project": "/p", "status": "pending",
                        "origin": "agent", "parentId": "OWN"})
            )
        );
        let (_, log) = with_fake(
            tool("create_task", json!({"title": "t", "project": "/q"})),
            None,
            ok,
        );
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].2.as_ref().unwrap()["project"], "/q");
        assert!(log[0].2.as_ref().unwrap().get("origin").is_none());
        let (res, log) = with_fake(
            tool("create_task", json!({"title": "t"})),
            Some("OWN"),
            |_, _| (200, json!({"origin": "organizer", "project": "/p"})),
        );
        assert_eq!(log.len(), 1);
        assert!(format!("{res:?}").contains("organizer may not create"));
        let (_, log) = with_fake(
            tool(
                "create_task",
                json!({"title": "t", "project": "/q", "urgent": true, "important": false, "taskType": "fix"}),
            ),
            None,
            ok,
        );
        assert_eq!(log[0].2.as_ref().unwrap()["taskType"], "fix");
        assert_eq!(log[0].2.as_ref().unwrap()["urgent"], true);
        assert_eq!(log[0].2.as_ref().unwrap()["important"], false);
    }

    #[test]
    fn agents_can_chain_tasks() {
        let (_, log) = with_fake(
            tool(
                "create_task",
                json!({"title": "t", "project": "/q", "dependsOn": ["#3", "ID9"], "inheritBranch": false}),
            ),
            None,
            ok,
        );
        assert_eq!(
            log[0].2.as_ref().unwrap()["dependsOn"],
            json!(["#3", "ID9"])
        );
        assert_eq!(log[0].2.as_ref().unwrap()["inheritBranch"], false);
        let (out, log) = with_fake(
            tool(
                "set_task_dependencies",
                json!({"taskId": "T2", "dependsOn": [3], "inheritBranch": true}),
            ),
            None,
            ok,
        );
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("PATCH", "/v1/tasks/T2")
        );
        assert_eq!(
            log[0].2,
            Some(json!({"dependsOn": [3], "inheritBranch": true}))
        );
        assert_eq!(out.unwrap()["result"]["isError"], false);
        for args in [
            json!({"dependsOn": []}),
            json!({"taskId": "T2"}),
            json!({"taskId": "T2", "dependsOn": "x"}),
        ] {
            let (out, log) = with_fake(tool("set_task_dependencies", args), None, ok);
            assert!(log.is_empty());
            assert_eq!(out.unwrap()["result"]["isError"], true);
        }
        let (out, _) = with_fake(
            tool(
                "set_task_dependencies",
                json!({"taskId": "T2", "dependsOn": ["T2"]}),
            ),
            None,
            |_, _| (400, json!({"error": "a task cannot depend on itself"})),
        );
        let r = &out.unwrap()["result"];
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"].as_str().unwrap().contains("400"));
    }

    #[test]
    fn collaboration_tools_map_to_routes() {
        let (_, log) = with_fake(
            tool(
                "prioritize_task",
                json!({"id": "T2", "urgent": true, "important": false, "rank": 1.5}),
            ),
            None,
            ok,
        );
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("PATCH", "/v1/tasks/T2")
        );
        assert_eq!(
            log[0].2,
            Some(json!({"urgent": true, "important": false, "rank": 1.5}))
        );
        for args in [json!({}), json!({"id": "T2"})] {
            let (out, log) = with_fake(tool("prioritize_task", args), None, ok);
            assert!(log.is_empty());
            assert_eq!(out.unwrap()["result"]["isError"], true);
        }
        let (_, log) = with_fake(
            tool("send_message", json!({"to": "T3", "body": "hi"})),
            Some("OWN"),
            ok,
        );
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("POST", "/v1/tasks/T3/messages")
        );
        assert_eq!(log[0].2, Some(json!({"body": "hi", "from": "OWN"})));
        for (args, own) in [
            (json!({"to": "T3", "body": "hi"}), None),
            (json!({"body": "hi"}), Some("OWN")),
            (json!({"to": "T3"}), Some("OWN")),
        ] {
            let (out, log) = with_fake(tool("send_message", args), own, ok);
            assert!(log.is_empty());
            assert_eq!(out.unwrap()["result"]["isError"], true);
        }
        let (out, log) = with_fake(tool("read_messages", json!({})), Some("OWN"), |_, _| {
            (200, json!([{"id": "m1"}]))
        });
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("GET", "/v1/tasks/OWN/messages?from=OWN")
        );
        assert_eq!(
            out.unwrap()["result"]["structuredContent"]["messages"][0]["id"],
            "m1"
        );
        let (out, log) = with_fake(tool("find_overlaps", json!({"id": "T4"})), None, |_, _| {
            (200, json!([]))
        });
        assert_eq!(log[0].1, "/v1/tasks/T4/overlaps");
        assert_eq!(
            out.unwrap()["result"]["structuredContent"],
            json!({"overlaps": []})
        );
        let (out, log) = with_fake(tool("find_overlaps", json!({})), None, ok);
        assert!(log.is_empty());
        assert_eq!(out.unwrap()["result"]["isError"], true);
    }

    #[test]
    fn update_progress_defaults_to_own() {
        let (_, log) = with_fake(
            tool(
                "update_task_progress",
                json!({"done": 2, "total": 5, "note": "tests"}),
            ),
            Some("OWN"),
            ok,
        );
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("PATCH", "/v1/tasks/OWN")
        );
        assert_eq!(
            log[0].2,
            Some(json!({"progress": {"done": 2, "total": 5, "note": "tests"}, "from": "OWN"}))
        );
        let (_, log) = with_fake(
            tool(
                "update_task_progress",
                json!({"id": "T2", "done": 1, "total": 1}),
            ),
            None,
            ok,
        );
        assert_eq!(log[0].1, "/v1/tasks/T2");
        assert_eq!(log[0].2, Some(json!({"progress": {"done": 1, "total": 1}})));
        let (out, log) = with_fake(
            tool("update_task_progress", json!({"done": 1, "total": 1})),
            None,
            ok,
        );
        assert!(log.is_empty());
        assert_eq!(out.unwrap()["result"]["isError"], true);
    }

    #[test]
    fn set_status_rules() {
        let refused = [
            (json!({"id": "OTHER", "status": "in_testing"}), Some("OWN")),
            (json!({"status": "completed"}), Some("OWN")),
            (json!({"status": "pending"}), Some("OWN")),
            (json!({"status": "in_testing"}), None),
        ];
        for (args, own) in refused {
            let (out, log) = with_fake(tool("set_task_status", args), own, ok);
            assert!(log.is_empty());
            assert_eq!(out.unwrap()["result"]["isError"], true);
        }
        for status in ["in_testing", "in_progress"] {
            let (out, log) = with_fake(
                tool("set_task_status", json!({"id": "OWN", "status": status})),
                Some("OWN"),
                ok,
            );
            assert_eq!(out.unwrap()["result"]["isError"], false, "{status}");
            assert_eq!(
                (log[1].0.as_str(), log[1].1.as_str()),
                ("PATCH", "/v1/tasks/OWN")
            );
            assert_eq!(log[1].2, Some(json!({"status": status, "from": "OWN"})));
        }
    }

    fn landed_answer(answer: (u16, Value)) -> impl Fn(&str, &str) -> (u16, Value) {
        move |_, t| {
            if t == "/v1/tasks/OWN/landed" {
                answer.clone()
            } else {
                (200, json!({"id": "OWN", "project": "/p", "branch": "sb/x"}))
            }
        }
    }

    #[test]
    fn set_status_merged_needs_the_branch_to_have_landed() {
        let call = |a: &dyn Fn(&str, &str) -> (u16, Value)| {
            with_fake(
                tool("set_task_status", json!({"id": "OWN", "status": "merged"})),
                Some("OWN"),
                a,
            )
        };
        for (answer, says) in [
            (
                (
                    200,
                    json!({"landed": false, "branch": "sb/x", "base": "next"}),
                ),
                "branch sb/x is not merged into next yet",
            ),
            (
                (
                    400,
                    json!({"error": "the task has no branch: nothing to mark as merged"}),
                ),
                "the task has no branch",
            ),
        ] {
            let (out, log) = call(&landed_answer(answer));
            let out = out.unwrap();
            assert_eq!(out["result"]["isError"], true);
            assert!(out.to_string().contains(says), "{out}");
            assert!(log.iter().all(|l| l.0 == "GET"), "no PATCH was sent");
        }
        let (out, log) = call(&landed_answer((
            200,
            json!({"landed": true, "branch": "sb/x", "base": "next"}),
        )));
        assert_eq!(out.unwrap()["result"]["isError"], false);
        assert!(log.iter().any(|l| l.1 == "/v1/tasks/OWN/landed"));
        let last = log.last().unwrap();
        assert_eq!(
            (last.0.as_str(), last.1.as_str(), last.2.clone()),
            (
                "PATCH",
                "/v1/tasks/OWN",
                Some(json!({"status": "merged", "from": "OWN"}))
            )
        );
    }

    fn configurator(m: &str, t: &str) -> (u16, Value) {
        match (m, t) {
            ("GET", "/v1/tasks/OWN") => (200, json!({"id": "OWN", "origin": "configurator"})),
            ("POST", "/v1/organize/proposals") => (201, json!({"id": "P1"})),
            _ => (200, json!({})),
        }
    }

    #[test]
    fn configurator_is_gated() {
        for (name, args) in [
            ("create_task", json!({"title": "t", "project": "/p"})),
            ("prioritize_task", json!({"id": "T2", "urgent": true})),
            ("set_task_status", json!({"status": "in_testing"})),
            (
                "set_task_dependencies",
                json!({"taskId": "T2", "dependsOn": ["T3"]}),
            ),
        ] {
            let (out, log) = with_fake(tool(name, args), Some("OWN"), configurator);
            assert_eq!(out.unwrap()["result"]["isError"], true, "{name}");
            assert!(log.iter().all(|l| l.0 == "GET"), "{name}");
        }
        let plan = json!({"version": 1, "actions": []});
        let (out, log) = with_fake(
            tool("propose_organization", json!({"plan": plan})),
            Some("OWN"),
            configurator,
        );
        let r = &out.unwrap()["result"];
        assert_eq!(r["isError"], false);
        assert_eq!(
            r["structuredContent"],
            json!({"proposalId": "P1", "status": "pending_review"})
        );
        assert_eq!(
            (log[1].0.as_str(), log[1].1.as_str()),
            ("POST", "/v1/organize/proposals")
        );
        assert_eq!(log[1].2, Some(json!({"plan": plan, "taskId": "OWN"})));
        for own in [None, Some("OWN")] {
            let (out, log) = with_fake(
                tool("propose_organization", json!({"plan": {}})),
                own,
                |_, _| (200, json!({"origin": "organizer"})),
            );
            assert_eq!(out.unwrap()["result"]["isError"], true);
            assert!(log.iter().all(|l| l.0 == "GET"));
        }
    }

    #[test]
    fn tools_that_reach_other_tasks_and_sessions_name_the_caller() {
        for (name, args) in [
            ("list_tasks", json!({"project": "/p"})),
            ("get_task", json!({"id": "T"})),
            ("await_task", json!({"id": "T", "timeoutSeconds": 0})),
            ("read_messages", json!({"id": "T"})),
            ("find_overlaps", json!({"id": "T"})),
            ("list_proofs", json!({"id": "T"})),
            (
                "update_task_progress",
                json!({"id": "T", "done": 1, "total": 2}),
            ),
            ("prioritize_task", json!({"id": "T", "urgent": true})),
            (
                "set_task_dependencies",
                json!({"taskId": "T", "dependsOn": []}),
            ),
            ("list_review_comments", json!({"worktree": "/w"})),
            ("resolve_review_comment", json!({"id": "rt-1", "note": "n"})),
            ("list_sessions", json!({})),
            ("get_session_brief", json!({"id": "L"})),
            ("list_projects", json!({})),
            ("list_worktrees", json!({"project": "/p"})),
            ("list_layout", json!({})),
        ] {
            let (_, log) = with_fake(tool(name, args), Some("OWN"), ok);
            let (method, target, body) = log.last().unwrap();
            let from = match method.as_str() {
                "GET" => target.ends_with("from=OWN"),
                _ => body.as_ref().unwrap()["from"] == "OWN",
            };
            assert!(from, "{name}: {method} {target} {body:?}");
        }
    }

    #[test]
    fn organize_tools_map_to_routes() {
        let (_, log) = with_fake(
            tool(
                "list_sessions",
                json!({"project": "/w/a b", "sinceDays": 30, "limit": 50}),
            ),
            None,
            |_, _| (200, json!({"sessions": []})),
        );
        assert_eq!(
            log[0].1,
            "/v1/organize/sessions?project=%2Fw%2Fa%20b&sinceDays=30&limit=50"
        );
        let (out, log) = with_fake(
            tool("get_session_brief", json!({"id": "L1"})),
            None,
            |_, _| {
                (
                    200,
                    json!({"goal": "g", "todos": [], "editedFiles": ["a"], "lastAssistantText": "bye", "workLog": [1, 2]}),
                )
            },
        );
        assert_eq!(log[0].1, "/v1/lines/L1/activity");
        let b = &out.unwrap()["result"]["structuredContent"];
        assert_eq!(b["lastMessage"], "bye");
        assert!(b.get("workLog").is_none());
        let (out, _) = with_fake(
            tool("get_session_brief", json!({"id": "L1"})),
            None,
            |_, _| (200, json!({"transcript": false, "workLog": []})),
        );
        let r = &out.unwrap()["result"];
        assert_eq!(r["isError"], true);
        assert_eq!(r["content"][0]["text"], "no transcript for line L1");
        let (out, log) = with_fake(
            tool("list_worktrees", json!({"project": "/r"})),
            None,
            |_, _| {
                (
                    200,
                    json!({"project": "/r", "worktrees": [{"path": "/r", "merged": false, "dirty": true, "sizeBytes": 9}]}),
                )
            },
        );
        assert_eq!(log[0].1, "/v1/projects/%2Fr/worktrees");
        let w = &out.unwrap()["result"]["structuredContent"]["worktrees"][0];
        assert_eq!(w["dirty"], true);
        assert!(w.get("sizeBytes").is_none());
        for (name, target) in [
            ("list_projects", "/v1/organize/projects"),
            ("list_layout", "/v1/organize/layout"),
        ] {
            let (_, log) = with_fake(tool(name, json!({})), None, |_, _| (200, json!({})));
            assert_eq!((log[0].0.as_str(), log[0].1.as_str()), ("GET", target));
        }
    }

    #[test]
    fn review_tools_map_to_routes() {
        let (out, log) = with_fake(
            tool("list_review_comments", json!({})),
            Some("OWN"),
            |_, t| {
                if t.starts_with("/v1/tasks/") {
                    (200, json!({"id": "OWN", "worktreePath": "/w/my wt"}))
                } else {
                    (200, json!([{"id": "rt-1"}]))
                }
            },
        );
        assert_eq!(log[0].1, "/v1/tasks/OWN");
        assert_eq!(
            log[1].1,
            "/v1/review/comments?worktree=%2Fw%2Fmy%20wt&status=sent&from=OWN"
        );
        let r = &out.unwrap()["result"];
        assert_eq!(r["structuredContent"]["threads"][0]["id"], "rt-1");
        let (_, log) = with_fake(
            tool(
                "list_review_comments",
                json!({"worktree": "/x", "status": "sent,addressed"}),
            ),
            None,
            |_, _| (200, json!([])),
        );
        assert_eq!(
            log[0].1,
            "/v1/review/comments?worktree=%2Fx&status=sent%2Caddressed"
        );
        let (out, log) = with_fake(
            tool(
                "resolve_review_comment",
                json!({"id": "rt-1", "note": "done"}),
            ),
            None,
            |_, _| (200, json!({"id": "rt-1", "status": "addressed"})),
        );
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("PATCH", "/v1/review/comments/rt-1")
        );
        assert_eq!(
            log[0].2,
            Some(json!({"status": "addressed", "note": "done"}))
        );
        assert_eq!(
            out.unwrap()["result"]["structuredContent"]["status"],
            "addressed"
        );
        let (out, log) = with_fake(
            tool("resolve_review_comment", json!({"id": "rt-1"})),
            None,
            ok,
        );
        assert!(log.is_empty());
        assert_eq!(out.unwrap()["result"]["isError"], true);
    }

    #[test]
    fn errors() {
        let (out, _) = with_fake(
            json!({"jsonrpc": "2.0", "id": 3, "method": "nope"}),
            None,
            ok,
        );
        assert_eq!(out.unwrap()["error"]["code"], -32601);
        let (out, log) = with_fake(tool("drop_tables", json!({})), None, ok);
        assert_eq!(out.unwrap()["error"]["code"], -32602);
        assert!(log.is_empty());
    }

    #[test]
    fn serve_lines() {
        let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\
{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
\n\
{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n\
not json\n";
        let mut out = vec![];
        let mut call = |_: &str, _: &str, _: Option<&Value>| Ok((200, Value::Null));
        serve(&input[..], &mut out, None, &mut call);
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[2]["id"], Value::Null);
        assert_eq!(lines[2]["error"]["code"], -32700);
    }

    #[test]
    fn cast_vote_defaults_to_the_reviewed_subtask() {
        let parent = |m: &str, _: &str| match m {
            "GET" => (200, json!({"id": "R", "parentId": "W"})),
            _ => (200, json!({"id": "W"})),
        };
        let (out, log) = with_fake(
            tool("cast_vote", json!({"approve": false, "reason": "no tests"})),
            Some("R"),
            parent,
        );
        assert!(out.unwrap()["result"]["isError"] != true);
        assert_eq!(
            (log[1].0.as_str(), log[1].1.as_str()),
            ("POST", "/v1/tasks/W/votes")
        );
        assert_eq!(
            log[1].2,
            Some(json!({"from": "R", "approve": false, "reason": "no tests"}))
        );
        let (_, log) = with_fake(
            tool(
                "cast_vote",
                json!({"taskId": "W2", "approve": true, "reason": "ok"}),
            ),
            Some("O"),
            ok,
        );
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].1, "/v1/tasks/W2/votes");
    }

    #[test]
    fn cast_vote_refuses_without_an_own_task_a_target_or_a_boolean() {
        let err = |args: Value, own: Option<&str>| {
            let mut call = |_: &str, _: &str, _: Option<&Value>| Ok((200, json!({"id": "R"})));
            run_tool("cast_vote", &args, own, &mut call).unwrap_err()
        };
        assert!(err(json!({"approve": true, "reason": "x"}), None).contains("OVERSEER_TASK_ID"));
        assert_eq!(
            err(json!({"approve": "yes", "reason": "x"}), Some("R")),
            "approve must be a boolean"
        );
        assert_eq!(
            err(json!({"approve": true, "reason": "x"}), Some("R")),
            "taskId is required: you do not review a subtask"
        );
    }

    #[test]
    fn create_task_passes_the_agent_through() {
        let (_, log) = with_fake(
            tool("create_task", json!({"title": "t", "agent": "gemini"})),
            Some("OWN"),
            ok,
        );
        assert_eq!(log[1].2.as_ref().unwrap()["agent"], "gemini");
    }

    #[test]
    fn tool_args_reads_the_name_and_a_json_object() {
        let a = |v: &[&str]| tool_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            a(&["create_task", r#"{"title":"t"}"#]).unwrap(),
            ("create_task".to_string(), json!({"title": "t"}))
        );
        assert_eq!(
            a(&["list_tasks"]).unwrap(),
            ("list_tasks".to_string(), json!({}))
        );
        assert!(a(&[]).unwrap_err().starts_with("usage: overseer tool"));
        assert!(a(&["x", "{}", "extra"]).is_err());
        assert!(a(&["x", "nope"]).unwrap_err().contains("JSON object"));
        assert!(a(&["x", "[1]"]).is_err());
    }

    #[test]
    fn vote_args_reads_the_verdict_reason_and_task() {
        let a = |v: &[&str]| vote_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            a(&["approve", "all", "good"]).unwrap(),
            json!({"approve": true, "reason": "all good"})
        );
        assert_eq!(
            a(&["reject", "bad", "--task", "W"]).unwrap(),
            json!({"approve": false, "reason": "bad", "taskId": "W"})
        );
        assert!(a(&["maybe"])
            .unwrap_err()
            .starts_with("usage: overseer vote"));
        assert!(a(&[]).is_err());
        assert!(a(&["approve", "--task"]).is_err());
    }

    fn text(out: &Option<Value>) -> String {
        out.as_ref().unwrap()["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn list_agents_keeps_installed_coding_agents() {
        let (out, log) = with_fake(tool("list_agents", json!({})), None, |_, _| {
            (
                200,
                json!([
                    {"id": "claude", "name": "Claude", "installed": true, "models": ["opus"], "efforts": ["high"], "verified": true},
                    {"id": "codex", "name": "Codex", "installed": false},
                    {"id": "shell", "name": "Shell", "installed": true}
                ]),
            )
        });
        assert_eq!(log[0].1, "/v1/agents");
        let v = &out.unwrap()["result"]["structuredContent"]["agents"];
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["id"], "claude");
        assert!(v[0].get("verified").is_none());
    }

    fn acp_fake(_: &str, t: &str) -> (u16, Value) {
        match t {
            "/v1/agents" => (
                200,
                json!([{"id": "claude", "name": "Claude", "installed": true}]),
            ),
            "/v1/acp/agents" => (
                200,
                json!([
                    {"id": "goose", "name": "goose", "agent": null, "available": true, "installed": true},
                    {"id": "kiro", "name": "Kiro", "agent": null, "available": false},
                    {"id": "claude", "name": "Claude", "agent": "claude", "available": true}
                ]),
            ),
            "/v1/tasks/OWN/acp-delegations" => {
                (201, json!({"id": "S1", "state": "busy", "readOnly": false}))
            }
            "/v1/tasks/OWN/acp-delegations/S1" => (
                200,
                json!({"id": "S1", "done": true, "status": "ready", "lastMessage": "hi"}),
            ),
            _ => (200, json!({"ok": true})),
        }
    }

    #[test]
    fn list_agents_adds_the_available_acp_only_agents() {
        let (out, _) = with_fake(tool("list_agents", json!({})), None, acp_fake);
        let v = out.unwrap()["result"]["structuredContent"]["agents"].clone();
        let ids: Vec<&str> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["claude", "goose"]);
        assert_eq!(v[1]["acp"], true);
    }

    #[test]
    fn list_agents_flags_terminal_agents_that_also_have_an_acp_mode() {
        let (out, _) = with_fake(tool("list_agents", json!({})), None, acp_fake);
        let v = out.unwrap()["result"]["structuredContent"]["agents"].clone();
        assert_eq!(v[0]["acpMode"], true);
        assert!(v[1].get("acpMode").is_none());
    }

    #[test]
    fn acp_true_runs_an_agent_with_a_terminal_mode_as_an_acp_session() {
        let (out, log) = with_fake(
            tool(
                "delegate_task",
                json!({"title": "t", "description": "d", "agent": "claude", "acp": true}),
            ),
            Some("OWN"),
            acp_fake,
        );
        assert_eq!(out.unwrap()["result"]["structuredContent"]["id"], "acp:S1");
        let (_, t, b) = log.last().unwrap();
        assert_eq!(t, "/v1/tasks/OWN/acp-delegations");
        assert_eq!(b.as_ref().unwrap()["acp"], true);
    }

    #[test]
    fn without_acp_an_agent_with_a_terminal_mode_still_becomes_a_task() {
        let (_, log) = with_fake(
            tool(
                "delegate_task",
                json!({"title": "t", "description": "d", "agent": "claude"}),
            ),
            Some("OWN"),
            acp_fake,
        );
        assert!(log.iter().all(|(_, t, _)| !t.contains("acp-delegations")));
    }

    #[test]
    fn acp_true_on_an_agent_without_an_acp_mode_is_refused() {
        let (out, log) = with_fake(
            tool(
                "delegate_task",
                json!({"title": "t", "description": "d", "agent": "gemini", "acp": true}),
            ),
            Some("OWN"),
            acp_fake,
        );
        let v = out.unwrap();
        assert!(v.to_string().contains("no ACP mode"), "{v}");
        assert!(log.iter().all(|(m, _, _)| m == "GET"));
    }

    #[test]
    fn delegating_to_an_acp_agent_opens_an_acp_delegation() {
        let (out, log) = with_fake(
            tool(
                "delegate_task",
                json!({"title": "t", "description": "d", "agent": "goose"}),
            ),
            Some("OWN"),
            acp_fake,
        );
        let v = out.unwrap()["result"]["structuredContent"].clone();
        assert_eq!(v["id"], "acp:S1");
        let (m, t, b) = log.last().unwrap();
        assert_eq!(
            (m.as_str(), t.as_str()),
            ("POST", "/v1/tasks/OWN/acp-delegations")
        );
        assert_eq!(b.as_ref().unwrap()["agent"], "goose");
    }

    #[test]
    fn acp_delegations_are_awaited_cancelled_and_messaged_by_their_prefixed_id() {
        let (out, log) = with_fake(
            tool("await_task", json!({"id": "acp:S1"})),
            Some("OWN"),
            acp_fake,
        );
        let v = out.unwrap()["result"]["structuredContent"].clone();
        assert_eq!(
            (v["done"].clone(), v["id"].clone(), v["lastMessage"].clone()),
            (json!(true), json!("acp:S1"), json!("hi"))
        );
        assert_eq!(log[0].1, "/v1/tasks/OWN/acp-delegations/S1");
        let (_, log) = with_fake(
            tool("cancel_task", json!({"id": "acp:S1"})),
            Some("OWN"),
            acp_fake,
        );
        assert_eq!(log[0].1, "/v1/tasks/OWN/acp-delegations/S1/cancel");
        let (_, log) = with_fake(
            tool(
                "send_session_message",
                json!({"to": "acp:S1", "body": "hey"}),
            ),
            Some("OWN"),
            acp_fake,
        );
        assert_eq!(log[0].1, "/v1/tasks/OWN/acp-delegations/S1/message");
        assert_eq!(log[0].2.as_ref().unwrap()["body"], "hey");
    }

    #[test]
    fn delegate_task_creates_an_auto_started_child_of_the_caller() {
        let (out, log) = with_fake(
            tool(
                "delegate_task",
                json!({"title": "t", "description": "d", "agent": "codex", "model": "m", "effort": "low"}),
            ),
            Some("OWN"),
            |_, t| match t {
                "/v1/tasks/OWN" => (200, json!({"project": "/p"})),
                _ => (201, json!({"id": "C"})),
            },
        );
        assert!(out.unwrap()["result"]["isError"] == false);
        let (m, t, b) = log.last().unwrap();
        assert_eq!((m.as_str(), t.as_str()), ("POST", "/v1/tasks"));
        let b = b.as_ref().unwrap();
        assert_eq!(b["status"], "auto");
        assert_eq!(b["parentId"], "OWN");
        assert_eq!(b["origin"], "agent");
        assert_eq!(
            (b["agent"].clone(), b["model"].clone(), b["effort"].clone()),
            (json!("codex"), json!("m"), json!("low"))
        );
        assert_eq!(b["project"], "/p");
    }

    #[test]
    fn delegate_task_needs_a_caller_an_agent_and_a_description() {
        let args = json!({"title": "t", "description": "d", "agent": "codex"});
        let (out, log) = with_fake(tool("delegate_task", args.clone()), None, ok);
        assert!(text(&out).contains("OVERSEER_TASK_ID"));
        assert!(log.is_empty());
        for k in ["agent", "description", "title"] {
            let mut a = args.clone();
            a.as_object_mut().unwrap().remove(k);
            let (out, _) = with_fake(tool("delegate_task", a), Some("OWN"), ok);
            assert!(text(&out).contains(k), "{k}");
        }
    }

    #[test]
    fn await_task_returns_the_result_once_the_task_is_in_review() {
        let (out, log) = with_fake(
            tool("await_task", json!({"id": "C"})),
            Some("OWN"),
            |_, t| match t {
                "/v1/tasks/C?from=OWN" => (
                    200,
                    json!({"id": "C", "status": "in_testing", "agent": "codex", "lineId": "L1", "cost": 0.5}),
                ),
                _ => (200, json!({"lastAssistantText": "done"})),
            },
        );
        let v = &out.unwrap()["result"]["structuredContent"];
        assert_eq!(v["done"], true);
        assert_eq!(v["lastMessage"], "done");
        assert_eq!(v["cost"], 0.5);
        assert_eq!(log.len(), 2);
    }

    #[test]
    fn await_task_names_the_tasks_that_still_block_a_queued_one() {
        let (out, _) = with_fake(
            tool("await_task", json!({"id": "C", "timeoutSeconds": 0})),
            Some("OWN"),
            |_, t| match t {
                "/v1/tasks/C?from=OWN" => (
                    200,
                    json!({"id": "C", "status": "auto", "dependsOn": ["R", "M", "X", "GONE"]}),
                ),
                "/v1/tasks/R?from=OWN" => (
                    200,
                    json!({"id": "R", "number": 2, "title": "r", "status": "in_testing"}),
                ),
                "/v1/tasks/M?from=OWN" => (200, json!({"id": "M", "status": "merged"})),
                "/v1/tasks/X?from=OWN" => (
                    200,
                    json!({"id": "X", "number": 4, "title": "x", "status": "completed", "error": "cancelled"}),
                ),
                _ => (404, json!({"error": "no task"})),
            },
        );
        let v = &out.unwrap()["result"]["structuredContent"];
        let ids: Vec<&str> = v["blockedBy"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|b| b["id"].as_str())
            .collect();
        assert_eq!(ids, ["R", "X"]);
        assert_eq!(v["done"], false);
    }

    #[test]
    fn await_task_reports_a_task_that_failed_to_start_as_done() {
        let (out, _) = with_fake(
            tool("await_task", json!({"id": "C"})),
            Some("OWN"),
            |_, _| {
                (
                    200,
                    json!({"id": "C", "status": "pending", "error": "boom"}),
                )
            },
        );
        let v = &out.unwrap()["result"]["structuredContent"];
        assert_eq!(
            (v["done"].clone(), v["error"].clone()),
            (json!(true), json!("boom"))
        );
    }

    #[test]
    fn await_task_gives_up_when_the_time_is_up() {
        let (out, log) = with_fake(
            tool("await_task", json!({"id": "C", "timeoutSeconds": 0})),
            Some("OWN"),
            |_, _| (200, json!({"id": "C", "status": "in_progress"})),
        );
        assert_eq!(out.unwrap()["result"]["structuredContent"]["done"], false);
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn cancel_task_and_session_messages_name_the_caller() {
        let (_, log) = with_fake(tool("cancel_task", json!({"id": "C"})), Some("OWN"), ok);
        assert_eq!(log[0].1, "/v1/tasks/C/cancel");
        assert_eq!(log[0].2.as_ref().unwrap()["from"], "OWN");
        let (_, log) = with_fake(
            tool("send_session_message", json!({"to": "L 1", "body": "hi"})),
            Some("OWN"),
            ok,
        );
        assert_eq!(log[0].1, "/v1/lines/L%201/agent-message");
        assert_eq!(log[0].2.as_ref().unwrap()["from"], "OWN");
        let (out, log) = with_fake(tool("cancel_task", json!({"id": "C"})), None, ok);
        assert!(text(&out).contains("OVERSEER_TASK_ID"));
        assert!(log.is_empty());
    }
}
