mod common;

use common::{bin, App};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn app(tag: &str, variants: &[(&str, &str)]) -> App {
    let envs: Vec<(String, String)> = variants
        .iter()
        .map(|(id, flags)| {
            (
                format!("OVERSEER_ACP_{id}"),
                format!("{} acp-stub {flags}", bin()),
            )
        })
        .collect();
    let refs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    App::with_env(tag, json!({"autoConcurrency": 0}), &refs)
}

fn cwd(app: &App) -> String {
    app.fx.wt.to_string_lossy().into_owned()
}

fn start(app: &App, agent: &str) -> String {
    let v = app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": agent, "cwd": cwd(app)}),
    );
    v["id"].as_str().unwrap().to_string()
}

fn path(id: &str, tail: &str) -> String {
    format!("/v1/acp/sessions/{id}{tail}")
}

fn state(app: &App, id: &str) -> Value {
    app.ok("GET", &path(id, ""), Value::Null)
}

fn until(app: &App, id: &str, want: &str) -> Value {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let s = state(app, id);
        if s["state"] == want {
            return s;
        }
        assert!(
            Instant::now() < end,
            "state {} never reached {want}: {s}",
            s["state"]
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn events(app: &App, id: &str) -> Vec<Value> {
    app.ok("GET", &path(id, "/events?after=0"), Value::Null)["events"]
        .as_array()
        .unwrap()
        .clone()
}

fn say(app: &App, id: &str, text: &str) -> Value {
    let v = app.ok(
        "POST",
        &path(id, "/prompt?wait=true&timeout=20000"),
        json!({"text": text}),
    );
    v["end"].clone()
}

fn ready(app: &App) -> String {
    let id = start(app, "goose");
    until(app, &id, "ready");
    id
}

#[test]
fn the_catalog_lists_every_acp_agent_and_marks_installed_ones() {
    let app = app("acp-cat", &[]);
    let v = app.ok("GET", "/v1/acp/agents", Value::Null);
    let rows = v.as_array().unwrap();
    assert!(rows.len() >= 40);
    for id in [
        "claude", "codex", "gemini", "opencode", "goose", "qwen", "kimi", "cursor", "copilot",
        "amp",
    ] {
        assert!(rows.iter().any(|r| r["id"] == id), "{id}");
    }
    let goose = rows.iter().find(|r| r["id"] == "goose").unwrap();
    assert_eq!(goose["installed"], true);
    let kiro = rows.iter().find(|r| r["id"] == "kiro").unwrap();
    assert_eq!(kiro["installed"], false);
    assert!(kiro["install"].as_str().unwrap().contains("kirodotdev"));
}

#[test]
fn a_prompt_streams_updates_and_ends_the_turn() {
    let app = app("acp-basic", &[]);
    let id = ready(&app);
    let s = state(&app, &id);
    assert_eq!(s["acpSessionId"], "stub-1");
    assert_eq!(s["modes"]["currentModeId"], "default");
    assert_eq!(s["agentInfo"]["name"], "stub");
    let end = say(&app, &id, "hello there");
    assert_eq!(end["stopReason"], "end_turn");
    assert_eq!(end["text"], "echo: hello there");
    let ev = events(&app, &id);
    let kinds: Vec<&str> = ev.iter().map(|e| e["t"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["state", "state", "prompt", "update", "turn_end"]);
    let seqs: Vec<u64> = ev.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1));
    assert_eq!(state(&app, &id)["lastReply"], "echo: hello there");
}

#[test]
fn async_prompt_returns_202_and_events_long_poll() {
    let app = app("acp-async", &[]);
    let id = ready(&app);
    let (code, v) = app.req("POST", &path(&id, "/prompt"), json!({"text": "hi"}));
    assert_eq!((code, v["turn"].clone()), (202, json!(1)));
    let v = app.ok("GET", &path(&id, "/events?after=0&wait=20000"), Value::Null);
    assert!(!v["events"].as_array().unwrap().is_empty());
    until(&app, &id, "ready");
    let after = app.ok("GET", &path(&id, "/events?after=999&wait=0"), Value::Null);
    assert!(after["events"].as_array().unwrap().is_empty());
}

#[test]
fn tool_calls_plans_thoughts_modes_and_titles_are_tracked() {
    let app = app("acp-updates", &[]);
    let id = ready(&app);
    say(&app, &id, "tool");
    say(&app, &id, "plan");
    let ev = events(&app, &id);
    let kinds: Vec<String> = ev
        .iter()
        .filter(|e| e["t"] == "update")
        .map(|e| e["update"]["sessionUpdate"].as_str().unwrap().to_string())
        .collect();
    for k in [
        "tool_call",
        "tool_call_update",
        "plan",
        "agent_thought_chunk",
        "agent_message_chunk",
    ] {
        assert!(kinds.iter().any(|x| x == k), "{k} in {kinds:?}");
    }
    let s = state(&app, &id);
    assert_eq!(s["plan"][0]["content"], "step one");
    assert_eq!(s["title"], "Stub title");
    assert_eq!(s["modes"]["currentModeId"], "plan");
}

#[test]
fn plan_and_tool_events_carry_the_fields_the_run_strip_reads() {
    let app = app("acp-progress", &[]);
    let id = ready(&app);
    say(&app, &id, "task");
    let ev = events(&app, &id);
    let upd = |k: &str| -> Vec<Value> {
        ev.iter()
            .filter(|e| e["t"] == "update" && e["update"]["sessionUpdate"] == k)
            .cloned()
            .collect()
    };
    let plan = &upd("plan")[0]["update"]["entries"];
    assert_eq!(plan[0]["status"], "completed");
    assert_eq!(plan[0]["priority"], "high");
    assert_eq!(plan[1]["content"], "write");
    assert_eq!(plan[1]["status"], "in_progress");
    let call = &upd("tool_call")[0];
    assert!(call["at"].as_u64().unwrap() > 0);
    assert_eq!(call["update"]["rawInput"]["subagent_type"], "Explore");
    assert_eq!(call["update"]["kind"], "other");
    assert_eq!(call["update"]["locations"][0]["path"], "src/a.rs");
    let done = &upd("tool_call_update")[0];
    assert_eq!(done["update"]["status"], "completed");
    assert!(done["at"].as_u64().unwrap() >= call["at"].as_u64().unwrap());
    let s = state(&app, &id);
    assert_eq!(s["plan"][1]["priority"], "low");
}

#[test]
fn permission_requests_wait_for_the_user_and_carry_the_choice_back() {
    let app = app("acp-perm", &[]);
    let id = ready(&app);
    app.ok("POST", &path(&id, "/prompt"), json!({"text": "perm"}));
    let req = loop {
        let s = state(&app, &id);
        if s["needsInput"] == true {
            break events(&app, &id)
                .into_iter()
                .find(|e| e["t"] == "permission")
                .unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(req["options"][0]["optionId"], "allow");
    assert_eq!(req["toolCall"]["title"], "Edit file");
    let rid = req["reqId"].as_str().unwrap();
    let (code, v) = app.req(
        "POST",
        &path(&id, &format!("/permissions/{rid}")),
        json!({"optionId": "bogus"}),
    );
    assert_eq!(
        (code, v["error"].clone()),
        (400, json!("option bogus is not offered"))
    );
    let (code, _) = app.req(
        "POST",
        &path(&id, &format!("/permissions/{rid}")),
        json!({}),
    );
    assert_eq!(code, 400);
    app.ok(
        "POST",
        &path(&id, &format!("/permissions/{rid}")),
        json!({"optionId": "allow"}),
    );
    until(&app, &id, "ready");
    assert_eq!(state(&app, &id)["lastReply"], "perm:allow");
    let (code, _) = app.req(
        "POST",
        &path(&id, &format!("/permissions/{rid}")),
        json!({"optionId": "allow"}),
    );
    assert_eq!(code, 404);
}

#[test]
fn cancelling_a_turn_cancels_pending_permissions_and_the_agent_stops_with_cancelled() {
    let app = app("acp-cancel", &[]);
    let id = ready(&app);
    app.ok("POST", &path(&id, "/prompt"), json!({"text": "perm"}));
    common::wait(|| state(&app, &id)["needsInput"] == true);
    app.ok("POST", &path(&id, "/cancel"), Value::Null);
    until(&app, &id, "ready");
    let end = events(&app, &id)
        .into_iter()
        .rev()
        .find(|e| e["t"] == "turn_end")
        .unwrap();
    assert_eq!(end["stopReason"], "cancelled");
    assert_eq!(state(&app, &id)["lastReply"], "perm:cancelled");
    app.ok("POST", &path(&id, "/prompt"), json!({"text": "slow"}));
    common::wait(|| state(&app, &id)["state"] == "busy");
    app.ok("POST", &path(&id, "/cancel"), Value::Null);
    until(&app, &id, "ready");
    let end = events(&app, &id)
        .into_iter()
        .rev()
        .find(|e| e["t"] == "turn_end")
        .unwrap();
    assert_eq!(end["stopReason"], "cancelled");
}

#[test]
fn a_second_prompt_while_busy_is_rejected_and_bad_bodies_are_400() {
    let app = app("acp-busy-second", &[]);
    let id = ready(&app);
    app.ok("POST", &path(&id, "/prompt"), json!({"text": "slow"}));
    let (code, v) = app.req("POST", &path(&id, "/prompt"), json!({"text": "again"}));
    assert_eq!(
        (code, v["error"].clone()),
        (409, json!("the agent is already working on a prompt"))
    );
    app.ok("POST", &path(&id, "/cancel"), Value::Null);
    until(&app, &id, "ready");
    for body in [
        json!({}),
        json!({"text": ""}),
        json!({"content": []}),
        json!({"content": [{"x": 1}]}),
    ] {
        let (code, _) = app.req("POST", &path(&id, "/prompt"), body);
        assert_eq!(code, 400);
    }
}

#[test]
fn the_agent_reads_and_writes_files_only_inside_the_worktree() {
    let app = app("acp-fs", &[]);
    let id = ready(&app);
    let wt = cwd(&app);
    std::fs::write(app.fx.wt.join("note.txt"), "line1\nline2\n").unwrap();
    say(&app, &id, &format!("read {wt}/note.txt"));
    assert_eq!(state(&app, &id)["lastReply"], "read:line1\nline2\n");
    say(&app, &id, &format!("write {wt}/out/new.txt hello"));
    assert_eq!(state(&app, &id)["lastReply"], "written");
    assert_eq!(
        std::fs::read_to_string(app.fx.wt.join("out/new.txt")).unwrap(),
        "hello"
    );
    say(&app, &id, "read /etc/passwd");
    assert!(state(&app, &id)["lastReply"]
        .as_str()
        .unwrap()
        .starts_with("readerr:path is outside"));
    say(&app, &id, &format!("write {wt}/../escape.txt x"));
    assert!(state(&app, &id)["lastReply"]
        .as_str()
        .unwrap()
        .starts_with("writeerr:"));
    assert!(!app.fx.wt.parent().unwrap().join("escape.txt").exists());
    say(&app, &id, &format!("write {wt}/.git/hooks/pre-commit x"));
    assert_eq!(
        state(&app, &id)["lastReply"],
        "writeerr:writing inside .git is not allowed"
    );
    say(&app, &id, &format!("read {wt}/missing.txt"));
    assert!(state(&app, &id)["lastReply"]
        .as_str()
        .unwrap()
        .starts_with("readerr:"));
}

#[test]
fn terminals_run_commands_in_the_worktree_and_report_exit_and_output() {
    let app = app("acp-term", &[]);
    let id = ready(&app);
    say(&app, &id, "term echo hi && pwd");
    let reply = state(&app, &id)["lastReply"].as_str().unwrap().to_string();
    assert!(reply.starts_with("term:0:hi\n"), "{reply}");
    assert!(
        reply.ends_with(app.fx.wt.file_name().unwrap().to_str().unwrap()),
        "{reply}"
    );
    say(&app, &id, "term exit 3");
    assert_eq!(state(&app, &id)["lastReply"], "term:3:");
}

#[test]
fn unknown_methods_and_foreign_sessions_get_json_rpc_errors() {
    let app = app("acp-errs", &[]);
    let id = ready(&app);
    say(&app, &id, "unknown");
    assert_eq!(state(&app, &id)["lastReply"], "unknown:-32601");
    say(&app, &id, "foreign /x");
    assert_eq!(state(&app, &id)["lastReply"], "foreign:-32602");
}

#[test]
fn malformed_output_from_the_agent_is_reported_and_survived() {
    let app = app("acp-garbage", &[]);
    let id = ready(&app);
    let end = say(&app, &id, "garbage");
    assert_eq!(end["stopReason"], "end_turn");
    assert_eq!(end["text"], "survived");
    let errs: Vec<Value> = events(&app, &id)
        .into_iter()
        .filter(|e| e["t"] == "error")
        .collect();
    assert_eq!(errs.len(), 2);
    assert!(errs[0]["message"].as_str().unwrap().contains("not JSON"));
}

#[test]
fn a_huge_reply_is_capped_in_the_turn_summary() {
    let app = app("acp-big", &[]);
    let id = ready(&app);
    let end = say(&app, &id, "bigout");
    assert!(end["text"].as_str().unwrap().len() <= 64 << 10);
}

#[test]
fn a_prompt_failure_is_an_error_turn_and_the_session_stays_usable() {
    let app = app("acp-promptfail", &[]);
    let id = ready(&app);
    let end = say(&app, &id, "error");
    assert_eq!(end["stopReason"], "error");
    assert_eq!(end["error"], "stub prompt failure");
    assert_eq!(say(&app, &id, "again")["stopReason"], "end_turn");
}

#[test]
fn an_agent_crash_mid_turn_ends_the_turn_and_the_next_prompt_resumes_it() {
    let app = app("acp-crash", &[]);
    let id = ready(&app);
    app.ok("POST", &path(&id, "/prompt"), json!({"text": "crash"}));
    let s = until(&app, &id, "stopped");
    assert!(
        s["error"]
            .as_str()
            .unwrap()
            .contains("stub crashed on purpose"),
        "{s}"
    );
    assert!(s["error"].as_str().unwrap().contains("code 3"));
    let end = events(&app, &id)
        .into_iter()
        .rev()
        .find(|e| e["t"] == "turn_end")
        .unwrap();
    assert_eq!(end["stopReason"], "error");
    let end = say(&app, &id, "back again");
    assert_eq!(end["text"], "echo: back again");
    let s = state(&app, &id);
    assert_eq!(s["acpSessionId"], "stub-1");
    let replays = events(&app, &id)
        .into_iter()
        .filter(|e| e["update"]["content"]["text"] == "replayed history")
        .count();
    assert_eq!(replays, 0);
}

#[test]
fn sessions_survive_a_daemon_restart_and_resume_with_session_load() {
    let mut app = app("acp-restart", &[]);
    let id = ready(&app);
    say(&app, &id, "remember this");
    app.crash_and_restart();
    let list = app.ok("GET", "/v1/acp/sessions", Value::Null);
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id.as_str())
        .unwrap();
    assert_eq!(row["state"], "stopped");
    assert_eq!(row["agent"], "goose");
    let ev = events(&app, &id);
    assert!(ev
        .iter()
        .any(|e| e["update"]["content"]["text"] == "echo: remember this"));
    let end = say(&app, &id, "after restart");
    assert_eq!(end["text"], "echo: after restart");
    let s = state(&app, &id);
    assert_eq!(s["acpSessionId"], "stub-1");
    let ev = events(&app, &id);
    assert!(!ev
        .iter()
        .any(|e| e["update"]["content"]["text"] == "replayed history"));
    let seqs: Vec<u64> = ev.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
}

#[test]
fn a_turn_open_at_a_kill_is_closed_when_the_session_loads_again() {
    let mut app = app("acp-kill-mid-turn", &[]);
    let id = ready(&app);
    let (code, _) = app.req("POST", &path(&id, "/prompt"), json!({"text": "task hold"}));
    assert_eq!(code, 202);
    let end = Instant::now() + Duration::from_secs(20);
    while !events(&app, &id)
        .iter()
        .any(|e| e["update"]["sessionUpdate"] == "tool_call")
    {
        assert!(Instant::now() < end, "no tool call seen");
        std::thread::sleep(Duration::from_millis(50));
    }
    app.crash_and_restart();
    let ev = events(&app, &id);
    let last = ev.last().unwrap();
    assert_eq!(last["t"], "state");
    assert_eq!(last["state"], "stopped");
    let ends: Vec<&Value> = ev.iter().filter(|e| e["t"] == "turn_end").collect();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0]["stopReason"], "interrupted");
    let seqs: Vec<u64> = ev.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    assert_eq!(state(&app, &id)["state"], "stopped");
}

#[test]
fn explicit_resume_restarts_a_stopped_session_and_rejects_a_running_one() {
    let app = app("acp-resume", &[]);
    let id = ready(&app);
    let (code, _) = app.req("POST", &path(&id, "/resume"), Value::Null);
    assert_eq!(code, 409);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    assert_eq!(state(&app, &id)["state"], "stopped");
    let (code, _) = app.req("POST", &path(&id, "/resume"), Value::Null);
    assert_eq!(code, 202);
    until(&app, &id, "ready");
}

#[test]
fn agents_without_load_support_get_a_fresh_context_and_a_notice() {
    let app = app("acp-noload", &[("KIMI", "--no-load")]);
    let id = start(&app, "kimi");
    until(&app, &id, "ready");
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    say(&app, &id, "again");
    let notices: Vec<Value> = events(&app, &id)
        .into_iter()
        .filter(|e| e["t"] == "notice")
        .collect();
    assert_eq!(notices.len(), 1);
    assert!(notices[0]["message"]
        .as_str()
        .unwrap()
        .contains("cannot reload"));
}

#[test]
fn agents_with_resume_only_and_failing_loads_are_handled() {
    let app = app(
        "acp-resumeonly",
        &[
            ("KIMI", "--no-load --resume-only"),
            ("QWEN", "--load-fails"),
        ],
    );
    let a = start(&app, "kimi");
    until(&app, &a, "ready");
    app.ok("POST", &path(&a, "/stop"), Value::Null);
    say(&app, &a, "again");
    assert!(!events(&app, &a).iter().any(|e| e["t"] == "notice"));
    let b = start(&app, "qwen");
    until(&app, &b, "ready");
    app.ok("POST", &path(&b, "/stop"), Value::Null);
    let end = say(&app, &b, "again");
    let n = events(&app, &b)
        .into_iter()
        .find(|e| e["t"] == "notice")
        .unwrap_or_else(|| panic!("{end} {:?}", events(&app, &b)));
    assert!(n["message"].as_str().unwrap().contains("could not reload"));
}

#[test]
fn a_fresh_context_after_a_failed_reload_carries_the_earlier_conversation() {
    let app = app("acp-seed", &[("QWEN", "--load-fails")]);
    let a = start(&app, "qwen");
    until(&app, &a, "ready");
    say(&app, &a, "remember the number 4242");
    app.ok("POST", &path(&a, "/stop"), Value::Null);
    let end = say(&app, &a, "what was it?");
    let text = end["text"].as_str().unwrap();
    assert!(text.contains("User: remember the number 4242"), "{text}");
    assert!(
        text.contains("Assistant: echo: remember the number 4242"),
        "{text}"
    );
    assert!(text.ends_with("what was it?"), "{text}");
    let shown = events(&app, &a)
        .into_iter()
        .rev()
        .find(|e| e["t"] == "prompt")
        .unwrap();
    assert_eq!(shown["content"][0]["text"], "what was it?");
    app.ok("POST", &path(&a, "/stop"), Value::Null);
    let again = say(&app, &a, "and now?");
    assert!(again["text"]
        .as_str()
        .unwrap()
        .contains("User: what was it?"));
}

#[test]
fn a_failed_load_falls_back_to_resume_before_starting_over() {
    let app = app("acp-resume-first", &[("QWEN", "--load-only-fails")]);
    let a = start(&app, "qwen");
    until(&app, &a, "ready");
    say(&app, &a, "first");
    app.ok("POST", &path(&a, "/stop"), Value::Null);
    let end = say(&app, &a, "second");
    assert_eq!(end["text"], "echo: second");
    assert!(!events(&app, &a).iter().any(|e| e["t"] == "notice"));
}

#[test]
fn authentication_is_surfaced_and_unlocks_the_session() {
    let app = app("acp-auth", &[("QWEN", "--auth")]);
    let id = start(&app, "qwen");
    let s = until(&app, &id, "auth_required");
    assert_eq!(s["authMethods"][0]["id"], "key");
    let (code, _) = app.req("POST", &path(&id, "/prompt"), json!({"text": "x"}));
    assert_eq!(code, 409);
    let (code, _) = app.req(
        "POST",
        &path(&id, "/authenticate"),
        json!({"methodId": "nope"}),
    );
    assert_eq!(code, 400);
    let (code, _) = app.req("POST", &path(&id, "/authenticate"), json!({}));
    assert_eq!(code, 400);
    app.ok(
        "POST",
        &path(&id, "/authenticate"),
        json!({"methodId": "key"}),
    );
    until(&app, &id, "ready");
    let (code, _) = app.req(
        "POST",
        &path(&id, "/authenticate"),
        json!({"methodId": "key"}),
    );
    assert_eq!(code, 409);
    assert_eq!(say(&app, &id, "hi")["stopReason"], "end_turn");
}

#[test]
fn an_auth_error_on_the_first_prompt_turns_the_session_into_auth_required() {
    let app = app("acp-auth-late", &[("QWEN", "--auth-on-prompt")]);
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    let end = say(&app, &id, "hi");
    assert_eq!(end["stopReason"], "error");
    let s = until(&app, &id, "auth_required");
    assert_eq!(s["authMethods"][0]["id"], "key");
    assert!(s["error"].as_str().unwrap().contains("Authentication"));
    app.ok(
        "POST",
        &path(&id, "/authenticate"),
        json!({"methodId": "key"}),
    );
    until(&app, &id, "ready");
    assert_eq!(say(&app, &id, "hi again")["stopReason"], "end_turn");
}

#[test]
fn signing_in_after_a_late_auth_error_keeps_the_live_session() {
    let app = app("acp-auth-late2", &[("QWEN", "--auth-on-prompt --no-load")]);
    let id = start(&app, "qwen");
    let before = until(&app, &id, "ready")["acpSessionId"].clone();
    say(&app, &id, "hi");
    until(&app, &id, "auth_required");
    let (code, _) = app.req(
        "POST",
        &path(&id, "/authenticate"),
        json!({"methodId": "nope"}),
    );
    assert_eq!(code, 400);
    until(&app, &id, "auth_required");
    app.ok(
        "POST",
        &path(&id, "/authenticate"),
        json!({"methodId": "key"}),
    );
    let s = until(&app, &id, "ready");
    assert_eq!(s["acpSessionId"], before);
    assert_eq!(say(&app, &id, "again")["text"], "echo: again");
    assert!(!events(&app, &id).iter().any(|e| e["t"] == "notice"));
}

#[test]
fn an_auth_error_without_auth_methods_leaves_the_session_ready() {
    let app = app("acp-auth-late3", &[("QWEN", "--auth-on-prompt-no-methods")]);
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    assert_eq!(say(&app, &id, "hi")["stopReason"], "error");
    assert_eq!(state(&app, &id)["state"], "ready");
}

#[test]
fn agents_that_need_an_env_switch_get_it_from_the_catalog() {
    let app = app("acp-env", &[("VTCODE", "--need-vt-env")]);
    let id = start(&app, "vtcode");
    until(&app, &id, "ready");
    assert_eq!(say(&app, &id, "hi")["stopReason"], "end_turn");
}

#[test]
fn startup_failures_become_a_failed_session_with_the_reason() {
    let app = app(
        "acp-fail",
        &[
            ("KIMI", "--die"),
            ("QWEN", "--future"),
            ("KIRO", "--noise-first"),
        ],
    );
    let a = start(&app, "kimi");
    let s = until(&app, &a, "failed");
    assert!(
        s["error"]
            .as_str()
            .unwrap()
            .contains("stub refuses to start"),
        "{s}"
    );
    let b = start(&app, "qwen");
    let s = until(&app, &b, "failed");
    assert!(
        s["error"].as_str().unwrap().contains("ACP version 99"),
        "{s}"
    );
    let c = start(&app, "kiro");
    until(&app, &c, "ready");
    assert!(events(&app, &c).iter().any(|e| e["t"] == "error"));
    let (code, _) = app.req("POST", &path(&a, "/prompt"), json!({"text": "x"}));
    assert_eq!(code, 202);
    until(&app, &a, "failed");
}

#[test]
fn start_validates_agent_cwd_and_installation() {
    let app = app("acp-validate", &[]);
    let post = |b: Value| app.req("POST", "/v1/acp/sessions", b);
    let (code, v) = post(json!({"agent": "nope", "cwd": cwd(&app)}));
    assert_eq!(
        (code, v["error"].clone()),
        (400, json!("unknown ACP agent nope"))
    );
    assert_eq!(post(json!({"agent": "goose", "cwd": "relative"})).0, 400);
    assert_eq!(
        post(json!({"agent": "goose", "cwd": "/no/such/dir"})).0,
        400
    );
    assert_eq!(post(json!({"agent": "goose"})).0, 400);
    let (code, v) = post(json!({"agent": "kiro", "cwd": cwd(&app)}));
    assert_eq!(code, 424);
    assert!(v["error"].as_str().unwrap().contains("not installed"));
}

#[test]
fn unknown_sessions_and_bad_ids_are_404_and_400() {
    let app = app("acp-ids", &[]);
    assert_eq!(app.req("GET", "/v1/acp/sessions/NOPE", Value::Null).0, 404);
    assert_eq!(
        app.req("GET", "/v1/acp/sessions/..%2Fx", Value::Null).0,
        400
    );
    assert_eq!(
        app.req("DELETE", "/v1/acp/sessions/NOPE", Value::Null).0,
        404
    );
    assert_eq!(
        app.req("POST", "/v1/acp/sessions/NOPE/prompt", json!({"text": "x"}))
            .0,
        404
    );
}

#[test]
fn a_mode_change_the_agent_does_not_announce_still_reaches_the_event_stream() {
    let app = app("acp-config-silent", &[("GOOSE", "--silent-set-mode")]);
    let id = ready(&app);
    app.ok("POST", &path(&id, "/config"), json!({"modeId": "plan"}));
    let modes: Vec<String> = events(&app, &id)
        .iter()
        .filter(|e| e["update"]["sessionUpdate"] == "current_mode_update")
        .filter_map(|e| e["update"]["currentModeId"].as_str().map(String::from))
        .collect();
    assert_eq!(modes.last().map(String::as_str), Some("plan"));
}

#[test]
fn mode_changes_go_through_set_mode_and_unknown_fields_are_400() {
    let app = app("acp-config", &[]);
    let id = ready(&app);
    app.ok("POST", &path(&id, "/config"), json!({"modeId": "plan"}));
    assert_eq!(state(&app, &id)["modes"]["currentModeId"], "plan");
    app.ok("POST", &path(&id, "/config"), json!({"modelId": "m"}));
    app.ok(
        "POST",
        &path(&id, "/config"),
        json!({"configId": "c", "value": true}),
    );
    assert_eq!(app.req("POST", &path(&id, "/config"), json!({})).0, 400);
}

#[test]
fn deleting_a_session_stops_the_agent_and_forgets_it() {
    let app = app("acp-delete", &[]);
    let id = ready(&app);
    app.ok("DELETE", &path(&id, ""), Value::Null);
    assert_eq!(app.req("GET", &path(&id, ""), Value::Null).0, 404);
    let list = app.ok("GET", "/v1/acp/sessions", Value::Null);
    assert!(list
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["id"] != id.as_str()));
}

#[test]
fn a_first_prompt_can_ride_along_with_the_start() {
    let app = app("acp-first", &[]);
    let v = app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": cwd(&app), "text": "kick off"}),
    );
    let id = v["id"].as_str().unwrap().to_string();
    common::wait(|| events(&app, &id).iter().any(|e| e["t"] == "turn_end"));
    assert_eq!(state(&app, &id)["lastReply"], "echo: kick off");
}

#[test]
fn an_idle_agent_is_stopped_to_free_memory_and_restarts_on_the_next_prompt() {
    let app = App::with_env(
        "acp-idle",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_ACP_IDLE_MS", "400")],
    );
    let id = ready(&app);
    until(&app, &id, "stopped");
    assert!(events(&app, &id)
        .iter()
        .any(|e| e["t"] == "notice" && e["message"].as_str().unwrap().contains("idle")));
    let end = say(&app, &id, "wake up");
    assert_eq!(end["text"], "echo: wake up");
    assert_eq!(state(&app, &id)["acpSessionId"], "stub-1");
}

#[test]
fn a_session_that_is_working_or_waiting_for_a_permission_is_not_reaped() {
    let app = App::with_env(
        "acp-idle-busy",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_ACP_IDLE_MS", "300")],
    );
    let id = app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": cwd(&app), "text": "perm"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    common::wait(|| state(&app, &id)["needsInput"] == true);
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(state(&app, &id)["needsInput"], true);
    assert_eq!(state(&app, &id)["state"], "busy");
}

#[test]
fn deleting_right_after_starting_leaves_no_agent_running() {
    let app = app("acp-race", &[]);
    for _ in 0..4 {
        let id = start(&app, "goose");
        app.ok("DELETE", &path(&id, ""), Value::Null);
    }
    std::thread::sleep(Duration::from_millis(1500));
    let list = app.ok("GET", "/v1/acp/sessions", Value::Null);
    assert!(list.as_array().unwrap().is_empty());
}

#[test]
fn a_session_whose_folder_was_removed_can_still_be_listed_and_deleted() {
    let mut app = app("acp-gone", &[]);
    let dir = app.fx.base.join("scratch");
    std::fs::create_dir_all(&dir).unwrap();
    let v = app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": dir.to_string_lossy()}),
    );
    let id = v["id"].as_str().unwrap().to_string();
    until(&app, &id, "ready");
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    app.crash_and_restart();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(app.req("GET", &path(&id, "/events"), Value::Null).0, 200);
    app.ok("DELETE", &path(&id, ""), Value::Null);
    assert_eq!(app.req("GET", &path(&id, ""), Value::Null).0, 404);
}

#[test]
fn an_agent_that_exits_while_a_helper_keeps_its_pipes_open_is_still_detected() {
    let app = app("acp-orphan", &[]);
    let id = ready(&app);
    app.ok("POST", &path(&id, "/prompt"), json!({"text": "orphan"}));
    let s = until(&app, &id, "stopped");
    assert!(s["error"].as_str().unwrap().contains("code 4"), "{s}");
}

fn capped(tag: &str, cap: usize) -> App {
    let envs = [
        (
            "OVERSEER_ACP_GOOSE".to_string(),
            format!("{} acp-stub", bin()),
        ),
        ("OVERSEER_ACP_MAX_LIVE".to_string(), cap.to_string()),
    ];
    let refs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    App::with_env(tag, json!({"autoConcurrency": 0}), &refs)
}

fn started(app: &App) -> String {
    let id = start(app, "goose");
    until(app, &id, "ready");
    id
}

#[test]
fn the_live_agent_cap_holds_on_start_resume_and_prompt() {
    let app = capped("acp-cap", 3);
    let ids: Vec<String> = (0..3).map(|_| started(&app)).collect();
    let (code, body) = app.req(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": cwd(&app)}),
    );
    assert_eq!(code, 429, "{body}");
    app.ok("POST", &path(&ids[0], "/stop"), Value::Null);
    let extra = started(&app);
    let (code, _) = app.req("POST", &path(&ids[0], "/resume"), Value::Null);
    assert_eq!(code, 429);
    let (code, _) = app.req("POST", &path(&ids[0], "/prompt"), json!({"text": "hi"}));
    assert_eq!(code, 429);
    assert_eq!(state(&app, &ids[0])["state"], "stopped");
    app.ok("DELETE", &path(&extra, ""), Value::Null);
    let (code, _) = app.req("POST", &path(&ids[0], "/prompt"), json!({"text": "hi"}));
    assert_eq!(code, 202);
    until(&app, &ids[0], "ready");
}

#[test]
fn a_concurrent_resume_storm_never_exceeds_the_cap() {
    let app = capped("acp-storm", 4);
    let ids: Vec<String> = (0..4).map(|_| started(&app)).collect();
    for id in &ids {
        app.ok("POST", &path(id, "/stop"), Value::Null);
    }
    let more: Vec<String> = (0..2).map(|_| started(&app)).collect();
    let codes: Vec<u16> = std::thread::scope(|sc| {
        let hs: Vec<_> = ids
            .iter()
            .cycle()
            .take(12)
            .map(|id| sc.spawn(|| app.req("POST", &path(id, "/resume"), Value::Null).0))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let ok = codes.iter().filter(|c| **c == 202).count();
    assert!(ok <= 2, "{codes:?}");
    assert!(
        codes.iter().all(|c| matches!(c, 202 | 409 | 429)),
        "{codes:?}"
    );
    std::thread::sleep(Duration::from_millis(800));
    let live = app
        .ok("GET", "/v1/acp/sessions", Value::Null)
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| matches!(r["state"].as_str(), Some("ready" | "busy" | "starting")))
        .count();
    assert!(live <= 4, "{live} live agents with a cap of 4");
    for id in &more {
        app.ok("POST", &path(id, "/stop"), Value::Null);
    }
}

#[test]
fn many_stopped_sessions_stay_listed_and_reload_from_disk_on_demand() {
    let app = capped("acp-many", 4);
    let mut ids = Vec::new();
    for _ in 0..80 {
        let id = start(&app, "goose");
        app.ok("POST", &path(&id, "/stop"), Value::Null);
        ids.push(id);
    }
    let list = app.ok("GET", "/v1/acp/sessions", Value::Null);
    assert_eq!(list.as_array().unwrap().len(), 80);
    let end = say(&app, &ids[0], "still here");
    assert_eq!(end["text"], "echo: still here");
}

#[test]
fn turn_numbers_continue_after_a_restart() {
    let mut app = app("acp-turns", &[]);
    let id = ready(&app);
    say(&app, &id, "one");
    say(&app, &id, "two");
    app.crash_and_restart();
    let r = app.ok("POST", &path(&id, "/prompt"), json!({"text": "three"}));
    assert_eq!(r["turn"], 3);
}

fn all_state(app: &App, id: &str) -> Value {
    let s = state(app, id);
    json!({
        "state": s["state"], "error": s["error"], "plan": s["plan"],
        "mode": s["modes"]["currentModeId"], "model": s["models"]["currentModelId"],
        "title": s["title"],
    })
}

#[test]
fn plan_modes_models_and_the_error_survive_a_daemon_restart() {
    let mut app = app("acp-reload-state", &[]);
    let id = ready(&app);
    say(&app, &id, "plan");
    say(&app, &id, "crash");
    until(&app, &id, "stopped");
    let before = all_state(&app, &id);
    assert_eq!(before["plan"][0]["content"], "step one");
    assert_eq!(before["mode"], "plan");
    assert_eq!(before["model"], "m1");
    assert!(before["error"].as_str().unwrap().contains("exited"));
    app.crash_and_restart();
    assert_eq!(all_state(&app, &id), before);
    let row = app.ok("GET", "/v1/acp/sessions", Value::Null);
    let row = row
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id.as_str())
        .unwrap()
        .clone();
    assert!(row["error"].as_str().unwrap().contains("exited"));
}

#[test]
fn a_failed_session_is_still_failed_with_its_reason_after_a_restart() {
    let mut app = app("acp-reload-failed", &[("KIMI", "--die")]);
    let id = start(&app, "kimi");
    until(&app, &id, "failed");
    app.crash_and_restart();
    let s = state(&app, &id);
    assert_eq!(s["state"], "failed");
    assert!(s["error"].as_str().unwrap().contains("stub refuses"), "{s}");
}

#[test]
fn an_evicted_session_comes_back_with_its_plan_mode_models_and_error() {
    let app = capped("acp-evicted", 4);
    let first = started(&app);
    say(&app, &first, "plan");
    say(&app, &first, "crash");
    until(&app, &first, "stopped");
    let before = all_state(&app, &first);
    assert_eq!(before["plan"][0]["content"], "step one");
    for _ in 0..80 {
        let id = start(&app, "goose");
        app.ok("POST", &path(&id, "/stop"), Value::Null);
    }
    assert_eq!(all_state(&app, &first), before);
}

fn running(tag: &str) -> usize {
    let out = std::process::Command::new("ps")
        .args(["-axo", "command"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains(tag) && l.contains("acp-stub") && !l.contains("acp-guard"))
        .count()
}

fn holds(mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    let mut steady = 0;
    while steady < 20 {
        assert!(Instant::now() < end, "the expected state never settled");
        steady = if f() { steady + 1 } else { 0 };
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn claim_stop_claim_storms_never_leave_an_agent_outside_the_cap() {
    let tag = "qa-storm-acp3";
    let envs = [
        (
            "OVERSEER_ACP_GOOSE".to_string(),
            format!("{} acp-stub {tag}", bin()),
        ),
        ("OVERSEER_ACP_MAX_LIVE".to_string(), "2".to_string()),
    ];
    let refs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let app = App::with_env("acp-claim-storm", json!({"autoConcurrency": 0}), &refs);
    let ids: Vec<String> = (0..2).map(|_| started(&app)).collect();
    std::thread::scope(|sc| {
        for id in &ids {
            for _ in 0..3 {
                sc.spawn(|| {
                    for _ in 0..60 {
                        app.req("POST", &path(id, "/resume"), Value::Null);
                        app.req("POST", &path(id, "/stop"), Value::Null);
                        app.req("POST", &path(id, "/resume"), Value::Null);
                    }
                });
            }
        }
    });
    for id in &ids {
        app.req("POST", &path(id, "/stop"), Value::Null);
    }
    holds(|| running(tag) == 0);
    assert_eq!(running(tag), 0, "agents outlived their stopped sessions");
    for id in &ids {
        app.req("POST", &path(id, "/resume"), Value::Null);
    }
    let live = |app: &App| {
        ids.iter()
            .filter(|id| matches!(state(app, id)["state"].as_str(), Some("ready" | "busy")))
            .count()
    };
    holds(|| {
        ids.iter().all(|id| state(&app, id)["state"] != "starting") && running(tag) == live(&app)
    });
    assert_eq!(running(tag), live(&app), "one agent per live session");
    for id in &ids {
        app.req("POST", &path(id, "/stop"), Value::Null);
    }
}

#[test]
fn a_session_load_that_never_answers_falls_back_to_a_fresh_context_with_the_transcript() {
    let envs = [
        (
            "OVERSEER_ACP_KIMI".to_string(),
            format!("{} acp-stub --hang-load", bin()),
        ),
        (
            "OVERSEER_ACP_LOAD_TIMEOUT_MS".to_string(),
            "600".to_string(),
        ),
    ];
    let refs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let app = App::with_env("acp-hang-load", json!({"autoConcurrency": 0}), &refs);
    let id = start(&app, "kimi");
    until(&app, &id, "ready");
    say(&app, &id, "remember 777");
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    let end = say(&app, &id, "what was it?");
    assert!(end["text"].as_str().unwrap().contains("User: remember 777"));
    let n = events(&app, &id)
        .into_iter()
        .find(|e| e["t"] == "notice")
        .unwrap();
    assert!(n["message"].as_str().unwrap().contains("in time"), "{n}");
    assert_eq!(state(&app, &id)["state"], "ready");
}

#[test]
fn a_session_load_that_keeps_replaying_is_not_timed_out() {
    let envs = [
        (
            "OVERSEER_ACP_KIMI".to_string(),
            format!("{} acp-stub --trickle-load", bin()),
        ),
        (
            "OVERSEER_ACP_LOAD_TIMEOUT_MS".to_string(),
            "600".to_string(),
        ),
    ];
    let refs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let app = App::with_env("acp-trickle-load", json!({"autoConcurrency": 0}), &refs);
    let id = start(&app, "kimi");
    until(&app, &id, "ready");
    say(&app, &id, "remember 888");
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    say(&app, &id, "again");
    assert!(events(&app, &id).iter().all(|e| e["t"] != "notice"));
    assert_eq!(state(&app, &id)["state"], "ready");
}

#[test]
fn an_agent_that_only_sends_blank_lines_still_times_out_on_initialize() {
    let envs = [
        (
            "OVERSEER_ACP_KIMI".to_string(),
            format!("{} acp-stub --chatty-init", bin()),
        ),
        (
            "OVERSEER_ACP_INIT_TIMEOUT_MS".to_string(),
            "500".to_string(),
        ),
    ];
    let refs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let app = App::with_env("acp-chatty-init", json!({"autoConcurrency": 0}), &refs);
    let id = start(&app, "kimi");
    let v = until(&app, &id, "failed");
    assert!(v["error"].as_str().unwrap().contains("in time"), "{v}");
}

#[test]
fn a_plan_sent_just_before_a_kill_is_still_there_after_the_restart() {
    let mut app = app("acp-plan-kill", &[]);
    let id = ready(&app);
    let (code, _) = app.req("POST", &path(&id, "/prompt"), json!({"text": "task hold"}));
    assert_eq!(code, 202);
    let end = Instant::now() + Duration::from_secs(20);
    while !events(&app, &id)
        .iter()
        .any(|e| e["update"]["sessionUpdate"] == "plan")
    {
        assert!(Instant::now() < end, "no plan seen");
        std::thread::sleep(Duration::from_millis(20));
    }
    app.crash_and_restart();
    let v = state(&app, &id);
    assert_eq!(v["state"], "stopped");
    assert_eq!(v["plan"].as_array().map(|p| p.len()), Some(2), "{v}");
}

fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, r)| !r.starts_with('Z')))
        .unwrap_or(false)
}

fn gone(pids: &[u32]) -> bool {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if pids.iter().all(|p| !alive(*p)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn agent_pids(app: &App) -> Vec<u32> {
    let file = app.fx.wt.join("stub-pids");
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if let Ok(t) = std::fs::read_to_string(&file) {
            let v: Vec<u32> = t
                .split_whitespace()
                .filter_map(|p| p.parse().ok())
                .collect();
            if v.len() == 2 {
                return v;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the stub never wrote its pids");
}

fn daemon_dies_with_its_agents(tag: &str, sig: i32) {
    let app = app(tag, &[("QWEN", "--grandchild")]);
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    let pids = agent_pids(&app);
    assert!(pids.iter().all(|p| alive(*p)));
    unsafe { libc::kill(app.daemon_pid() as i32, sig) };
    assert!(
        gone(&pids),
        "agent or its grandchild outlived the daemon: {:?}",
        pids.iter()
            .map(|p| std::fs::read_to_string(format!("/proc/{p}/stat")).unwrap_or_default())
            .collect::<Vec<_>>()
    );
}

#[test]
fn sigterm_of_the_daemon_leaves_no_agent_or_grandchild() {
    daemon_dies_with_its_agents("acp-orphan-term", libc::SIGTERM);
}

#[test]
fn sigint_of_the_daemon_leaves_no_agent_or_grandchild() {
    daemon_dies_with_its_agents("acp-orphan-int", libc::SIGINT);
}

#[test]
fn kill_9_of_the_daemon_leaves_no_agent_or_grandchild() {
    daemon_dies_with_its_agents("acp-orphan-kill", libc::SIGKILL);
}

#[test]
fn agents_started_from_a_short_lived_thread_survive_it() {
    let app = app("acp-orphan-thread", &[("QWEN", "--grandchild")]);
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    let pids = agent_pids(&app);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(pids.iter().all(|p| alive(*p)));
    assert_eq!(say(&app, &id, "hi")["stopReason"], "end_turn");
}

#[test]
fn stopping_a_session_kills_the_agent_and_its_grandchild() {
    let app = app("acp-orphan-stop", &[("QWEN", "--grandchild")]);
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    let pids = agent_pids(&app);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    assert!(gone(&pids));
}

#[test]
fn a_stale_agent_from_a_dead_daemon_is_reaped_at_startup() {
    let mut app = app("acp-orphan-stale", &[]);
    let mut sleeper = std::process::Command::new("sleep");
    sleeper.arg("300").current_dir(&app.fx.wt);
    std::os::unix::process::CommandExt::process_group(&mut sleeper, 0);
    let mut child = sleeper.spawn().unwrap();
    let pid = child.id();
    let stamp = String::from_utf8(
        std::process::Command::new("ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    let dir = app.fx.state.join("acp-pids");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("stale"),
        format!("{pid}\t{stamp}\tsleep\t{}", app.fx.wt.display()),
    )
    .unwrap();
    app.crash_and_restart();
    let end = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    let dead = child.try_wait().unwrap().is_some();
    let _ = child.kill();
    assert!(dead, "the stale agent survived the daemon start");
}

#[test]
fn a_non_auth_32000_on_prompt_is_a_normal_error_even_with_auth_methods() {
    let app = app("acp-busy", &[("QWEN", "--busy-on-prompt")]);
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    let end = say(&app, &id, "hi");
    assert_eq!(end["stopReason"], "error");
    assert!(
        end["error"]
            .as_str()
            .unwrap_or_default()
            .contains("overloaded")
            || events(&app, &id)
                .iter()
                .any(|e| e.to_string().contains("overloaded"))
    );
    assert_eq!(state(&app, &id)["state"], "ready");
}

fn sig_ignored(pid: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("SigIgn:"))
        .map(|v| u64::from_str_radix(v.trim(), 16).unwrap())
        .unwrap()
}

#[test]
fn the_agent_and_its_children_keep_sigint_and_sigquit_enabled() {
    let app = app("acp-orphan-sigs", &[("QWEN", "--grandchild")]);
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    for pid in agent_pids(&app) {
        assert_eq!(
            sig_ignored(pid) & 0b110,
            0,
            "SIGINT/SIGQUIT ignored in {pid}"
        );
    }
}

#[test]
fn a_grandchild_dies_when_the_agent_itself_is_killed() {
    let app = app("acp-orphan-agentkill", &[("QWEN", "--grandchild")]);
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    let pids = agent_pids(&app);
    unsafe { libc::kill(pids[0] as i32, libc::SIGKILL) };
    assert!(gone(&pids[1..]), "the grandchild outlived its agent");
}

#[test]
fn a_stale_pidfile_never_kills_an_unrelated_group_in_the_project() {
    let mut app = app("acp-orphan-spare", &[]);
    let mut other = std::process::Command::new("sleep");
    other.arg("300").current_dir(&app.fx.wt);
    std::os::unix::process::CommandExt::process_group(&mut other, 0);
    let mut child = other.spawn().unwrap();
    let dir = app.fx.state.join("acp-pids");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("stale"),
        format!(
            "{}\tThu Jan  1 00:00:00 1970\tvtcode\t{}",
            child.id(),
            app.fx.wt.display()
        ),
    )
    .unwrap();
    app.crash_and_restart();
    std::thread::sleep(Duration::from_millis(500));
    let survived = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(survived, "an unrelated process was killed by the reap");
}

fn claude_rows(app: &App) -> Vec<String> {
    app.ok("GET", "/v1/lines?all=true", Value::Null)
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["line"]["agent"] == "claude")
        .filter_map(|l| l["line"]["agentSessionId"].as_str().map(str::to_string))
        .collect()
}

#[cfg(target_os = "linux")]
#[test]
fn an_acp_agents_own_claude_process_and_transcript_are_not_external_sessions() {
    let app = app("qa-acp-own", &[("GOOSE", "qa-acp-own --claude-live")]);
    let claude = app.fx.base.join("home/.claude");
    let projects = claude.join("projects/p");
    std::fs::create_dir_all(&projects).unwrap();
    let cwd = cwd(&app);
    let transcript = |sid: &str| {
        std::fs::write(
            projects.join(format!("{sid}.jsonl")),
            format!("{{\"type\":\"user\",\"sessionId\":\"{sid}\",\"cwd\":\"{cwd}\"}}\n"),
        )
        .unwrap();
    };
    transcript("external-1");
    transcript("stub-1");
    let id = start(&app, "goose");
    until(&app, &id, "ready");
    let sessions = claude.join("sessions");
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_dir(&sessions).map_or(0, |d| d.count()) == 0 {
        assert!(
            Instant::now() < deadline,
            "the stub never wrote its session"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1500));
    let rows = claude_rows(&app);
    assert!(rows.contains(&"external-1".to_string()), "{rows:?}");
    assert!(
        !rows.contains(&"claude-live-session".to_string()),
        "{rows:?}"
    );
    assert!(!rows.contains(&"stub-1".to_string()), "{rows:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_stale_session_file_on_a_reused_pid_under_a_guard_keeps_its_external_row() {
    let app = app("qa-acp-reuse", &[("GOOSE", "qa-acp-reuse --claude-live")]);
    let claude = app.fx.base.join("home/.claude");
    let projects = claude.join("projects/p");
    std::fs::create_dir_all(&projects).unwrap();
    let cwd = cwd(&app);
    std::fs::write(
        projects.join("external-1.jsonl"),
        format!("{{\"type\":\"user\",\"sessionId\":\"external-1\",\"cwd\":\"{cwd}\"}}\n"),
    )
    .unwrap();
    let id = start(&app, "goose");
    until(&app, &id, "ready");
    let sessions = claude.join("sessions");
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_dir(&sessions).map_or(0, |d| d.count()) == 0 {
        assert!(
            Instant::now() < deadline,
            "the stub never wrote its session"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let file = std::fs::read_dir(&sessions)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(
        &file,
        json!({"sessionId": "external-1", "cwd": cwd, "procStart": "1", "startedAt": 1000})
            .to_string(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(claude_rows(&app).contains(&"external-1".to_string()));
}

#[cfg(target_os = "linux")]
#[test]
fn a_removed_acp_session_stops_hiding_its_transcript() {
    let app = app("qa-acp-rm", &[("GOOSE", "qa-acp-rm")]);
    let projects = app.fx.base.join("home/.claude/projects/p");
    std::fs::create_dir_all(&projects).unwrap();
    let cwd = cwd(&app);
    std::fs::write(
        projects.join("stub-1.jsonl"),
        format!("{{\"type\":\"user\",\"sessionId\":\"stub-1\",\"cwd\":\"{cwd}\"}}\n"),
    )
    .unwrap();
    let id = start(&app, "goose");
    until(&app, &id, "ready");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!claude_rows(&app).contains(&"stub-1".to_string()));
    app.ok("DELETE", &path(&id, ""), Value::Null);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(claude_rows(&app).contains(&"stub-1".to_string()));
}

fn terminal_grandchild(app: &App, id: &str, on_started: impl FnOnce(u32)) {
    let pidfile = app.fx.wt.join("term-pid");
    let _ = std::fs::remove_file(&pidfile);
    std::thread::scope(|s| {
        s.spawn(|| {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                app.req(
                    "POST",
                    &path(id, "/prompt?wait=true&timeout=20000"),
                    json!({"text": "term sleep 301 & echo $! > term-pid; sleep 300"}),
                )
            }));
        });
        let end = Instant::now() + Duration::from_secs(10);
        let pid = loop {
            if let Some(p) = std::fs::read_to_string(&pidfile)
                .ok()
                .and_then(|t| t.trim().parse().ok())
            {
                break p;
            }
            assert!(Instant::now() < end, "the terminal never started");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(alive(pid));
        on_started(pid);
    });
}

#[test]
fn kill_9_of_the_daemon_leaves_no_terminal_grandchild() {
    let app = app("acp-term-kill9", &[]);
    let id = ready(&app);
    terminal_grandchild(&app, &id, |pid| {
        unsafe { libc::kill(app.daemon_pid() as i32, libc::SIGKILL) };
        assert!(gone(&[pid]), "a terminal's child outlived the daemon");
    });
}

#[test]
fn stopping_a_session_kills_the_process_tree_of_a_running_terminal() {
    let app = app("acp-term-stop", &[]);
    let id = ready(&app);
    terminal_grandchild(&app, &id, |pid| {
        app.ok("POST", &path(&id, "/stop"), Value::Null);
        assert!(gone(&[pid]), "a terminal's child outlived the session");
    });
}

#[test]
fn a_missing_terminal_command_fails_the_create_call() {
    let app = app("acp-term-missing", &[]);
    let id = ready(&app);
    say(&app, &id, "term nosuchcmd-xyz");
    let reply = state(&app, &id)["lastReply"].as_str().unwrap().to_string();
    assert!(reply.starts_with("term:"), "{reply}");
}

#[test]
fn a_signal_right_after_the_guard_starts_never_orphans_its_command() {
    let tag = format!("30{}", std::process::id() % 1000);
    for i in 0..60u64 {
        let mut g = std::process::Command::new(bin())
            .args(["acp-guard", "sleep", &tag])
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_micros(i * 100));
        unsafe { libc::kill(g.id() as i32, libc::SIGTERM) };
        let _ = g.wait();
    }
    std::thread::sleep(Duration::from_millis(300));
    let left = std::process::Command::new("pgrep")
        .args(["-fx", &format!("sleep {tag}")])
        .output()
        .unwrap();
    let _ = std::process::Command::new("pkill")
        .args(["-fx", &format!("sleep {tag}")])
        .status();
    assert!(left.stdout.is_empty(), "the guard orphaned a command");
}

#[test]
fn an_agent_run_through_npx_starts_in_the_project_and_npx_in_an_empty_directory() {
    use std::os::unix::fs::PermissionsExt;
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("acp-npx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("bin")).unwrap();
    let script = |name: &str, body: String| {
        let p = d.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    script(
        "npx",
        format!(
            "pwd -P > \"$0.cwd\"\nls -A > \"$0.ls\"\nls -ld . > \"$0.mode\"\necho \"$1 $2 $3 $4\" > \"$0.args\"\nexport npm_config_call=\"$5\" npm_config_package=\"$2\" npm_config_script_shell=/bin/sh\nPATH=\"{}:$PATH\" sh -c \"$5\"\n",
            d.join("bin").display()
        ),
    );
    script(
        "bin/qwen",
        format!(
            "pwd -P > \"$0.cwd\"\necho \"$@\" > \"$0.args\"\nenv > \"$0.env\"\nexec {} acp-stub\n",
            bin()
        ),
    );
    let app = App::with_env(
        "acp-npx",
        json!({"autoConcurrency": 0}),
        &[("PATH", &format!("{}:/usr/bin:/bin", d.display()))],
    );
    let project = app.fx.base.join("my \"$HOME\" project");
    std::fs::create_dir_all(&project).unwrap();
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&project)
        .status()
        .unwrap()
        .success());
    let project = project.canonicalize().unwrap();
    let read = |name: &str| std::fs::read_to_string(d.join(name)).unwrap();
    let id = app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "qwen", "cwd": project}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    until(&app, &id, "ready");
    let first = read("npx.cwd");
    for round in 0..2 {
        if round == 1 {
            app.ok("POST", &path(&id, "/stop"), json!({}));
            until(&app, &id, "stopped");
            app.ok("POST", &path(&id, "/resume"), json!({}));
            until(&app, &id, "ready");
            assert_ne!(read("npx.cwd"), first);
        }
        let home = app.fx.state.canonicalize().unwrap().join("acp").join(&id);
        assert!(
            read("npx.cwd").starts_with(home.to_str().unwrap()),
            "{}",
            read("npx.cwd")
        );
        assert_eq!(read("npx.ls"), "node_modules\n");
        assert!(
            read("npx.mode").starts_with("drwx------"),
            "{}",
            read("npx.mode")
        );
        assert!(
            read("npx.args").starts_with("--yes --package=@qwen-code/qwen-code@"),
            "{}",
            read("npx.args")
        );
        assert_eq!(read("bin/qwen.cwd").trim_end(), project.to_str().unwrap());
        assert_eq!(read("bin/qwen.args"), "--acp\n");
        assert!(!read("bin/qwen.env").contains("npm_config_"));
    }
    assert_eq!(
        std::fs::read_dir(app.fx.state.join("acp").join(&id).join("run"))
            .unwrap()
            .count(),
        1
    );
    app.ok(
        "POST",
        &format!("{}?wait=true&timeout=30000", path(&id, "/prompt")),
        json!({"text": "mcp-call create_task {\"title\":\"follow up\"}"}),
    );
    let made = app.ok("GET", "/v1/tasks", Value::Null);
    let made = made
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["title"] == "follow up")
        .unwrap_or_else(|| panic!("{made}"));
    assert_eq!(made["project"], project.to_str().unwrap());
    app.ok("DELETE", &path(&id, ""), Value::Null);
}

#[test]
fn an_installed_agent_starts_in_the_project() {
    use std::os::unix::fs::PermissionsExt;
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("acp-installed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let qwen = d.join("qwen");
    std::fs::write(
        &qwen,
        format!("#!/bin/sh\npwd -P > \"$0.cwd\"\nexec {} acp-stub\n", bin()),
    )
    .unwrap();
    std::fs::set_permissions(&qwen, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = App::with_env(
        "acp-installed",
        json!({"autoConcurrency": 0}),
        &[("PATH", &format!("{}:/usr/bin:/bin", d.display()))],
    );
    let id = start(&app, "qwen");
    until(&app, &id, "ready");
    let at = std::fs::read_to_string(d.join("qwen.cwd")).unwrap();
    let want = app.fx.wt.canonicalize().unwrap();
    assert_eq!(at.trim(), want.to_str().unwrap());
}
