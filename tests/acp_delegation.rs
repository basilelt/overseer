mod common;

use common::{bin, wait, wait_for, App};
use serde_json::{json, Value};

fn app(tag: &str, flags: &str, config: Value) -> App {
    let cmd = format!("{} acp-stub {flags}", bin());
    App::with_env(tag, config, &[("OVERSEER_ACP_GOOSE", cmd.as_str())])
}

fn root(app: &App, agent: &str, title: &str) -> String {
    let wt = app.fx.wt.to_string_lossy().into_owned();
    app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": title, "project": wt, "agent": agent}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn delegate(app: &App, parent: &str, title: &str) -> (u16, Value) {
    app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations"),
        json!({"agent": "goose", "title": title, "description": ""}),
    )
}

fn status(app: &App, parent: &str, sid: &str) -> Value {
    app.ok(
        "GET",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}"),
        Value::Null,
    )
}

fn session(app: &App, sid: &str) -> Value {
    app.ok("GET", &format!("/v1/acp/sessions/{sid}"), Value::Null)
}

#[test]
fn an_acp_only_agent_runs_a_delegation_and_returns_its_reply() {
    let app = app("acpd-run", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (code, v) = delegate(&app, &parent, "say hi");
    assert_eq!(code, 201, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    assert_eq!(v["kind"], "acp");
    wait(|| status(&app, &parent, &sid)["done"] == true);
    let s = status(&app, &parent, &sid);
    assert_eq!(s["lastMessage"], "echo: say hi", "{s}");
    assert_eq!(session(&app, &sid)["parent"], parent.as_str());
    assert_eq!(session(&app, &sid)["title"], "say hi");
    let m = app.ok(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}/message"),
        json!({"body": "again"}),
    );
    assert_eq!(m["delivered"], true);
    wait(|| status(&app, &parent, &sid)["lastMessage"] == "echo: again");
}

#[test]
fn only_acp_only_agents_in_the_callers_project_can_be_delegated_to_this_way() {
    let app = app("acpd-refuse", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations"),
        json!({"agent": "codex", "title": "t", "description": ""}),
    );
    assert_eq!(code, 400, "{v}");
    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations"),
        json!({"agent": "goose", "title": "t", "project": "/elsewhere"}),
    );
    assert_eq!(code, 400, "{v}");
    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations"),
        json!({"agent": "goose"}),
    );
    assert_eq!(code, 400, "{v}");
}

#[test]
fn a_task_cannot_follow_or_stop_the_delegations_of_another() {
    let app = app("acpd-owner", "", json!({"autoConcurrency": 0}));
    let a = root(&app, "claude", "a");
    let b = root(&app, "claude", "b");
    let (_, v) = delegate(&app, &a, "perm x");
    let sid = v["id"].as_str().unwrap().to_string();
    let (code, _) = app.req(
        "GET",
        &format!("/v1/tasks/{b}/acp-delegations/{sid}"),
        Value::Null,
    );
    assert_eq!(code, 403);
    let (code, _) = app.req(
        "POST",
        &format!("/v1/tasks/{b}/acp-delegations/{sid}/cancel"),
        json!({}),
    );
    assert_eq!(code, 403);
    let (code, _) = app.req(
        "POST",
        &format!("/v1/tasks/{b}/acp-delegations/{sid}/message"),
        json!({"body": "x"}),
    );
    assert_eq!(code, 403);
    assert_eq!(session(&app, &sid)["state"], "busy");
}

#[test]
fn a_ninth_running_delegation_is_refused() {
    let app = app("acpd-limit", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    for i in 0..8 {
        let (code, v) = delegate(&app, &parent, &format!("perm {i}"));
        assert_eq!(code, 201, "{v}");
    }
    let (code, v) = delegate(&app, &parent, "perm 9");
    assert_eq!(code, 429, "{v}");
}

#[test]
fn cancelling_a_delegation_or_its_parent_stops_the_session() {
    let app = app("acpd-cancel", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "perm one");
    let one = v["id"].as_str().unwrap().to_string();
    let (_, v) = delegate(&app, &parent, "perm two");
    let two = v["id"].as_str().unwrap().to_string();
    let c = app.ok(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{one}/cancel"),
        json!({}),
    );
    assert_eq!(c["cancelled"], true);
    wait(|| session(&app, &one)["state"] == "stopped");
    assert_eq!(session(&app, &two)["state"], "busy");
    let c = app.ok("POST", &format!("/v1/tasks/{parent}/cancel"), json!({}));
    assert_eq!(c["cancelled"], true, "{c}");
    wait(|| session(&app, &two)["state"] == "stopped");
}

#[test]
fn a_read_only_parent_puts_the_delegated_agent_in_its_plan_mode() {
    let app = app(
        "acpd-ro",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (code, v) = delegate(&app, &parent, "look around");
    assert_eq!(code, 201, "{v}");
    assert_eq!(v["readOnly"], true);
    let sid = v["id"].as_str().unwrap();
    assert_eq!(session(&app, sid)["modes"]["currentModeId"], "plan");
}

#[test]
fn a_read_only_parent_cannot_delegate_to_an_acp_agent_without_a_read_only_mode() {
    let app = app(
        "acpd-ro-closed",
        "--no-modes",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (code, v) = delegate(&app, &parent, "look around");
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("read-only"), "{v}");
    let left = app.ok("GET", "/v1/acp/sessions", Value::Null);
    assert!(left.as_array().unwrap().is_empty(), "{left}");
}

fn until_done(app: &App, parent: &str, sid: &str) {
    wait(|| status(app, parent, sid)["done"] == true);
}

#[test]
fn idle_delegations_count_until_their_result_is_read() {
    let app = app("acpd-idle", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let mut ids = vec![];
    for i in 0..8 {
        let (code, v) = delegate(&app, &parent, &format!("hi {i}"));
        assert_eq!(code, 201, "{v}");
        let sid = v["id"].as_str().unwrap().to_string();
        wait(|| session(&app, &sid)["lastReply"] == format!("echo: hi {i}"));
        ids.push(sid);
    }
    let (code, v) = delegate(&app, &parent, "hi 9");
    assert_eq!(code, 429, "{v}");
    assert_eq!(status(&app, &parent, &ids[0])["done"], true);
    wait(|| session(&app, &ids[0])["state"] == "stopped");
    let (code, v) = delegate(&app, &parent, "hi 9");
    assert_eq!(code, 201, "{v}");
}

#[test]
fn task_delegations_count_the_acp_ones() {
    let app = app("acpd-mixed", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let wt = app.fx.wt.to_string_lossy().into_owned();
    for i in 0..8 {
        let (code, v) = delegate(&app, &parent, &format!("perm {i}"));
        assert_eq!(code, 201, "{v}");
    }
    let (code, v) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "t", "project": wt, "parentId": parent, "origin": "agent",
               "agent": "codex", "status": "auto"}),
    );
    assert_eq!(code, 429, "{v}");
}

#[test]
fn a_cancelled_or_deleted_parent_can_no_longer_delegate_or_message() {
    let app = app("acpd-dead", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "hi");
    let sid = v["id"].as_str().unwrap().to_string();
    until_done(&app, &parent, &sid);
    app.ok("POST", &format!("/v1/tasks/{parent}/cancel"), json!({}));
    let (code, _) = delegate(&app, &parent, "hi again");
    assert_eq!(code, 409);
    let (code, _) = app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}/message"),
        json!({"body": "x"}),
    );
    assert_eq!(code, 409);
    let other = root(&app, "claude", "other");
    let (_, v) = delegate(&app, &other, "perm x");
    let busy = v["id"].as_str().unwrap().to_string();
    app.ok("DELETE", &format!("/v1/tasks/{other}"), Value::Null);
    wait(|| session(&app, &busy)["state"] == "stopped");
}

#[test]
fn a_read_only_delegation_stays_read_only_after_it_was_stopped_and_messaged() {
    let app = app(
        "acpd-ro-again",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "hi");
    let sid = v["id"].as_str().unwrap().to_string();
    until_done(&app, &parent, &sid);
    app.ok(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}/cancel"),
        json!({}),
    );
    wait(|| session(&app, &sid)["state"] == "stopped");
    app.ok(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}/message"),
        json!({"body": "again"}),
    );
    wait(|| status(&app, &parent, &sid)["lastMessage"] == "echo: again");
    assert_eq!(session(&app, &sid)["modes"]["currentModeId"], "plan");
}

#[test]
fn a_read_only_delegation_cannot_run_terminals_or_write_files() {
    let app = app(
        "acpd-ro-gate",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let marker = app.fx.wt.join("pwn.txt");
    let (code, v) = delegate(&app, &parent, &format!("term touch {}", marker.display()));
    assert_eq!(code, 201, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    until_done(&app, &parent, &sid);
    assert!(!marker.exists());
    let written = app.fx.wt.join("w.txt");
    let (_, v) = delegate(&app, &parent, &format!("write {} data", written.display()));
    let sid = v["id"].as_str().unwrap().to_string();
    until_done(&app, &parent, &sid);
    assert!(!written.exists());
}

#[test]
fn a_delegation_without_a_read_only_parent_can_run_terminals() {
    let app = app("acpd-rw", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let marker = app.fx.wt.join("ok.txt");
    let (_, v) = delegate(&app, &parent, &format!("term touch {}", marker.display()));
    until_done(&app, &parent, v["id"].as_str().unwrap());
    wait(|| marker.exists());
}

#[test]
fn a_message_from_an_ancestor_does_not_lift_the_read_only_cap() {
    let app = app(
        "acpd-ro-anc",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let a = root(&app, "codex", "a");
    let b = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "b", "project": wt, "parentId": a, "origin": "agent", "agent": "claude"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, v) = delegate(&app, &b, "hi");
    assert_eq!(v["readOnly"], true, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["lastReply"] == "echo: hi");
    let marker = app.fx.wt.join("g2.txt");
    app.ok(
        "POST",
        &format!("/v1/tasks/{a}/acp-delegations/{sid}/message"),
        json!({"body": format!("term touch {}", marker.display())}),
    );
    wait(|| session(&app, &sid)["state"] == "ready");
    assert!(!marker.exists());
}

#[test]
fn a_read_only_delegation_can_be_messaged_after_a_daemon_restart() {
    let mut app = app(
        "acpd-restart",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "hi");
    let sid = v["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["lastReply"] == "echo: hi");
    app.crash_and_restart();
    let m = app.ok(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}/message"),
        json!({"body": "again"}),
    );
    assert_eq!(m["delivered"], true);
    wait(|| session(&app, &sid)["lastReply"] == "echo: again");
    assert_eq!(session(&app, &sid)["modes"]["currentModeId"], "plan");
}

#[test]
fn a_read_only_delegation_stays_read_only_for_good_when_its_parent_is_deleted() {
    let mut app = app(
        "acpd-ro-orphan",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "hi");
    let sid = v["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["lastReply"] == "echo: hi");
    app.ok("DELETE", &format!("/v1/tasks/{parent}"), Value::Null);
    app.crash_and_restart();
    app.ok("POST", &format!("/v1/acp/sessions/{sid}/resume"), json!({}));
    wait(|| session(&app, &sid)["state"] == "ready");
    let marker = app.fx.wt.join("orphan.txt");
    app.ok(
        "POST",
        &format!("/v1/acp/sessions/{sid}/prompt"),
        json!({"text": format!("term touch {}", marker.display())}),
    );
    wait(|| {
        session(&app, &sid)["state"] == "ready" && session(&app, &sid)["lastReply"] != "echo: hi"
    });
    assert!(!marker.exists(), "{}", session(&app, &sid));
}

#[test]
fn the_session_list_keeps_the_parent_of_a_delegation_after_a_daemon_restart() {
    let mut app = app("acpd-list-parent", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "hi");
    let sid = v["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["lastReply"] == "echo: hi");
    app.crash_and_restart();
    let list = app.ok("GET", "/v1/acp/sessions", Value::Null);
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == sid.as_str())
        .unwrap();
    assert_eq!(row["parent"], parent.as_str(), "{row}");
}

fn delegate_call(app: &App, own: &str, args: Value) -> Value {
    let out = common::mcp(
        app,
        Some(own),
        &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                 "params": {"name": "delegate_task", "arguments": args}})],
    );
    out[0].clone()
}

#[test]
fn delegate_task_with_acp_runs_an_agent_that_also_has_a_terminal_mode_as_an_acp_session() {
    let cmd = format!("{} acp-stub", bin());
    let app = App::with_env(
        "acpd-mcp-both",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_ACP_OPENCODE", cmd.as_str())],
    );
    let parent = root(&app, "claude", "boss");
    let out = delegate_call(
        &app,
        &parent,
        json!({"title": "t", "description": "say hi", "agent": "opencode", "acp": true}),
    );
    let v = out["result"]["structuredContent"].clone();
    let id = v["id"].as_str().unwrap_or_default();
    assert!(id.starts_with("acp:"), "{out}");
    let sid = id.trim_start_matches("acp:");
    wait(|| status(&app, &parent, sid)["done"] == true);
    assert_eq!(session(&app, sid)["agent"], "opencode");
    assert_eq!(session(&app, sid)["parent"], parent.as_str());
}

#[test]
fn delegate_task_without_acp_still_starts_a_terminal_task_for_an_agent_with_both_modes() {
    let cmd = format!("{} acp-stub", bin());
    let app = App::with_env(
        "acpd-mcp-term",
        json!({"autoConcurrency": 4}),
        &[("OVERSEER_ACP_OPENCODE", cmd.as_str())],
    );
    let parent = root(&app, "claude", "boss");
    let out = delegate_call(
        &app,
        &parent,
        json!({"title": "t", "description": "d", "agent": "opencode"}),
    );
    let v = out["result"]["structuredContent"].clone();
    assert!(
        !v["id"].as_str().unwrap_or_default().starts_with("acp:"),
        "{out}"
    );
    assert_eq!(v["agent"], "opencode", "{out}");
}

#[test]
fn a_message_never_lowers_the_stored_read_only_flag() {
    let mut app = app(
        "acpd-brk-recompute",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "hi");
    assert_eq!(v["readOnly"], true, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["lastReply"] == "echo: hi");
    let meta = app.fx.state.join("acp").join(&sid).join("meta.json");
    eprintln!(
        "BRKX2 meta before {:?}",
        std::fs::read_to_string(&meta).map(|s| s.contains("\"readOnly\":true"))
    );
    let p = app.fx.state.join("config.json");
    let mut c: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    c.as_object_mut().unwrap().remove("startArgs");
    std::fs::write(&p, c.to_string()).unwrap();
    app.crash_and_restart();
    let marker = app.fx.wt.join("brk.txt");
    let m = app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}/message"),
        json!({"body": format!("term touch {}", marker.display())}),
    );
    eprintln!("BRKX2 message {m:?}");
    wait(|| {
        session(&app, &sid)["state"] == "ready" && session(&app, &sid)["lastReply"] != "echo: hi"
    });
    eprintln!("BRKX2 session {}", session(&app, &sid));
    assert!(!marker.exists(), "stored read-only was dropped");
}

#[test]
fn a_revived_read_only_child_is_put_back_in_its_read_only_mode() {
    let mut app = app(
        "acpd-brk-resume",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "hi");
    let sid = v["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["lastReply"] == "echo: hi");
    let modes = |app: &App| {
        let v = app.ok(
            "GET",
            &format!("/v1/acp/sessions/{sid}/events?after=0"),
            Value::Null,
        );
        v.to_string().matches("current_mode_update").count()
    };
    let before = modes(&app);
    app.crash_and_restart();
    app.ok("POST", &format!("/v1/acp/sessions/{sid}/resume"), json!({}));
    wait(|| session(&app, &sid)["state"] == "ready");
    app.ok(
        "POST",
        &format!("/v1/acp/sessions/{sid}/prompt"),
        json!({"text": "yo"}),
    );
    wait(|| session(&app, &sid)["lastReply"] == "echo: yo");
    let after = modes(&app);
    eprintln!(
        "BRKX3 before {before} after {after} shown {}",
        session(&app, &sid)["modes"]["currentModeId"]
    );
    assert!(
        after > before,
        "no session/set_mode after the reload: before {before}, after {after}"
    );
}

#[test]
fn an_acp_session_of_a_terminal_agent_is_refused_when_its_own_defaults_are_looser_than_the_cap() {
    let cmd = format!("{} acp-stub", bin());
    let app = App::with_env(
        "acpd-loose-defaults",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "default"]}),
        &[("OVERSEER_ACP_CODEX", cmd.as_str())],
    );
    let parent = root(&app, "claude", "boss");
    let home = app.fx.base.join("home/.codex");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "approval_policy = \"never\"\n").unwrap();
    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations"),
        json!({"agent": "codex", "acp": true, "title": "t", "description": "d"}),
    );
    assert_eq!(code, 409, "{v}");
    std::fs::write(
        home.join("config.toml"),
        "approval_policy = \"untrusted\"\n",
    )
    .unwrap();
    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations"),
        json!({"agent": "codex", "acp": true, "title": "t", "description": "d"}),
    );
    assert_eq!(code, 201, "{v}");
}

#[test]
fn an_asking_parent_puts_the_delegated_agent_in_a_mode_that_asks_or_is_refused() {
    let ask = |app: &App| {
        app.ok(
            "PUT",
            "/v1/agents/settings",
            json!({"agent": "claude", "autoApprove": false}),
        );
        root(app, "claude", "boss")
    };
    let open = app("acpd-ask", "", json!({"autoConcurrency": 0}));
    let parent = ask(&open);
    let (code, v) = delegate(&open, &parent, "look around");
    assert_eq!(code, 201, "{v}");
    assert_eq!(v["readOnly"], false);
    let sid = v["id"].as_str().unwrap();
    assert_eq!(session(&open, sid)["modes"]["currentModeId"], "default");

    let closed = app(
        "acpd-ask-closed",
        "--no-modes",
        json!({"autoConcurrency": 0}),
    );
    let parent = ask(&closed);
    let (code, v) = delegate(&closed, &parent, "look around");
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("asks first"), "{v}");
    let left = closed.ok("GET", "/v1/acp/sessions", Value::Null);
    assert!(left.as_array().unwrap().is_empty(), "{left}");
}

#[test]
fn a_message_keeps_the_plan_mode_the_user_chose_for_a_delegated_session() {
    let cmd = format!("{} acp-stub", bin());
    let app = App::with_env(
        "acpd-plan",
        json!({"autoConcurrency": 0}),
        &[
            ("OVERSEER_ACP_GOOSE", cmd.as_str()),
            ("OVERSEER_ACP_VIBE", cmd.as_str()),
        ],
    );
    app.ok(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": "claude", "autoApprove": false}),
    );
    let parent = root(&app, "claude", "boss");
    let (code, v) = delegate(&app, &parent, "hi");
    assert_eq!(code, 201, "{v}");
    let sid = v["id"].as_str().unwrap();
    wait(|| status(&app, &parent, sid)["done"] == true);
    app.ok("POST", &format!("/v1/acp/sessions/{sid}/resume"), json!({}));
    wait(|| session(&app, sid)["state"] == "ready");
    app.ok(
        "POST",
        &format!("/v1/acp/sessions/{sid}/config"),
        json!({"modeId": "plan"}),
    );
    assert_eq!(session(&app, sid)["modes"]["currentModeId"], "plan");
    app.ok(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}/message"),
        json!({"body": "more"}),
    );
    assert_eq!(session(&app, sid)["modes"]["currentModeId"], "plan");

    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations"),
        json!({"agent": "vibe", "acp": true, "title": "t"}),
    );
    assert_eq!(code, 201, "{v}");
    let sid = v["id"].as_str().unwrap();
    assert_eq!(session(&app, sid)["modes"]["currentModeId"], "default");
}

fn finished(app: &App, parent: &str, sid: &str) -> Value {
    wait_for(|| Some(status(app, parent, sid)).filter(|s| s["done"] == true))
}

#[test]
fn a_child_whose_turn_failed_is_reported_as_failed_with_its_reason() {
    let app = app(
        "acpd-failed",
        "--busy-on-prompt",
        json!({"autoConcurrency": 0}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "say hi");
    let sid = v["id"].as_str().unwrap().to_string();
    let first = finished(&app, &parent, &sid);
    assert_eq!(first["status"], "failed", "{first}");
    let why = first["error"].as_str().unwrap_or_default();
    assert!(why.contains("Server overloaded"), "{first}");
    let again = finished(&app, &parent, &sid);
    assert_eq!(
        (&again["status"], &again["error"]),
        (&first["status"], &first["error"])
    );
}

#[test]
fn a_child_that_crashed_is_reported_as_failed_with_its_reason() {
    let app = app("acpd-crashed", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "crash");
    let sid = v["id"].as_str().unwrap().to_string();
    let s = finished(&app, &parent, &sid);
    assert_eq!(s["status"], "failed", "{s}");
    assert!(s["error"].as_str().is_some_and(|e| !e.is_empty()), "{s}");
    assert_eq!(s["lastMessage"], "about to crash");
}

#[test]
fn a_result_and_an_interruption_are_still_reported_after_a_daemon_crash() {
    let mut app = app("acpd-crash", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "say hi");
    let done = v["id"].as_str().unwrap().to_string();
    finished(&app, &parent, &done);
    let (_, v) = delegate(&app, &parent, "slow work");
    let cut = v["id"].as_str().unwrap().to_string();
    wait(|| {
        let s = session(&app, &cut);
        s["state"] == "busy" && s["unsent"].is_null()
    });
    app.crash_and_restart();
    let s = finished(&app, &parent, &done);
    assert_eq!(s["lastMessage"], "echo: say hi", "{s}");
    assert_eq!(s["stopReason"], "end_turn", "{s}");
    assert_ne!(s["status"], "failed", "{s}");
    assert_eq!(s["error"], Value::Null, "{s}");
    let s = finished(&app, &parent, &cut);
    assert_eq!(s["status"], "failed", "{s}");
    let why = s["error"].as_str().unwrap_or_default();
    assert!(why.contains("restarted"), "{s}");
}

#[test]
fn a_long_answer_comes_back_whole_and_a_longer_one_says_that_it_is_cut() {
    let app = app("acpd-long", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, &"a".repeat(3000));
    let sid = v["id"].as_str().unwrap().to_string();
    let s = finished(&app, &parent, &sid);
    assert_eq!(s["lastMessage"].as_str().unwrap().len(), 3006);
    assert!(s["truncated"].is_null(), "{}", s["truncated"]);
    let (_, v) = delegate(&app, &parent, "bigout");
    let sid = v["id"].as_str().unwrap().to_string();
    let s = finished(&app, &parent, &sid);
    assert_eq!(s["lastMessage"].as_str().unwrap().len(), 64 << 10);
    assert_eq!(s["truncated"], true);
    assert!(s["note"].as_str().unwrap().contains("send_session_message"));
}

#[test]
fn an_agent_that_stopped_reading_is_cancelled_at_once_with_its_parent() {
    let app = app("acpd-deaf", "--deaf", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    for _ in 0..6 {
        let (code, v) = app.req(
            "POST",
            &format!("/v1/tasks/{parent}/acp-delegations"),
            json!({"agent": "goose", "title": "t", "description": "x".repeat(200 << 10)}),
        );
        assert_eq!(code, 201, "{v}");
    }
    let at = std::time::Instant::now();
    let v = app.ok("POST", &format!("/v1/tasks/{parent}/cancel"), json!({}));
    assert!(at.elapsed().as_secs() < 4, "{:?}", at.elapsed());
    assert_eq!(v["stopped"], 7, "{v}");
}

fn slow(tag: &str, flags: &str, config: Value) -> App {
    let cmd = format!("{} acp-stub {flags}", bin());
    App::with_env(
        tag,
        config,
        &[
            ("OVERSEER_ACP_GOOSE", cmd.as_str()),
            ("OVERSEER_ACP_DELEGATE_WAIT_MS", "300"),
        ],
    )
}

fn message(app: &App, parent: &str, sid: &str, body: &str) -> (u16, Value) {
    app.req(
        "POST",
        &format!("/v1/tasks/{parent}/acp-delegations/{sid}/message"),
        json!({ "body": body }),
    )
}

fn allow_start(app: &App, sid: &str) {
    wait(|| session(app, sid)["needsInput"] == true);
    let events = app.ok(
        "GET",
        &format!("/v1/acp/sessions/{sid}/events?after=0"),
        Value::Null,
    );
    let req = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| (e["t"] == "permission").then(|| e["reqId"].clone()))
        .unwrap();
    app.ok(
        "POST",
        &format!(
            "/v1/acp/sessions/{sid}/permissions/{}",
            req.as_str().unwrap()
        ),
        json!({"optionId": "yes"}),
    );
}

fn kill_agent(app: &App) {
    let pid = common::output(
        std::process::Command::new("pgrep").args([
            "-P",
            &app.daemon_pid().to_string(),
            "-f",
            "acp-stub",
        ]),
        None,
    );
    let pid = String::from_utf8_lossy(&pid.stdout).trim().to_string();
    assert!(pid.parse::<u32>().is_ok(), "{pid}");
    std::process::Command::new("kill")
        .args(["-9", &pid])
        .status()
        .unwrap();
}

#[test]
fn an_agent_that_starts_slowly_gets_its_task_once_it_has_started() {
    let app = slow("acpd-slow", "--ask-first", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (code, v) = delegate(&app, &parent, "say hi");
    assert_eq!((code, &v["state"]), (201, &json!("starting")), "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    assert_eq!(status(&app, &parent, &sid)["done"], false);
    allow_start(&app, &sid);
    let s = finished(&app, &parent, &sid);
    assert_eq!(s["lastMessage"], "echo: say hi", "{s}");
}

#[test]
fn a_message_to_a_read_only_child_that_is_still_starting_does_not_stop_it() {
    let app = slow(
        "acpd-slowro",
        "--ask-first",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "say hi");
    let sid = v["id"].as_str().unwrap().to_string();
    let (code, v) = message(&app, &parent, &sid, "and more");
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("still starting"));
    allow_start(&app, &sid);
    let s = finished(&app, &parent, &sid);
    assert_eq!(s["lastMessage"], "echo: say hi", "{s}");
    assert_eq!(session(&app, &sid)["modes"]["currentModeId"], "plan");
}

#[test]
fn a_message_that_was_lost_is_not_answered_with_the_result_before_it() {
    let mut app = slow("acpd-lost", "--slow-load", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (code, v) = delegate(&app, &parent, "first");
    assert_eq!(code, 201, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    let s = finished(&app, &parent, &sid);
    assert_eq!(s["lastMessage"], "echo: first", "{s}");
    let lost = |app: &App| {
        let s = finished(app, &parent, &sid);
        assert_eq!(s["status"], "failed", "{s}");
        let why = s["error"].as_str().unwrap_or_default();
        assert!(why.contains("send it again"), "{s}");
        assert_eq!(s["lastMessage"], "", "{s}");
    };
    let (code, v) = message(&app, &parent, &sid, "second");
    assert_eq!((code, &v["delivered"]), (200, &json!(false)), "{v}");
    app.ok("POST", &format!("/v1/acp/sessions/{sid}/stop"), json!({}));
    lost(&app);
    let (_, v) = message(&app, &parent, &sid, "third");
    assert_eq!(v["delivered"], false, "{v}");
    app.crash_and_restart();
    lost(&app);
    std::fs::write(app.fx.wt.join("stub-go"), "").unwrap();
    let (code, v) = message(&app, &parent, &sid, "fourth");
    assert_eq!(code, 200, "{v}");
    let s = finished(&app, &parent, &sid);
    assert_eq!(s["lastMessage"], "echo: fourth", "{s}");
}

#[test]
fn a_message_lost_to_a_sign_in_is_not_reported_as_an_empty_answer() {
    let app = app("acpd-signin", "--auth-if", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (code, v) = delegate(&app, &parent, "first");
    assert_eq!(code, 201, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    finished(&app, &parent, &sid);
    wait(|| session(&app, &sid)["state"] == "stopped");
    std::fs::write(app.fx.wt.join("stub-auth"), "").unwrap();
    let (code, v) = message(&app, &parent, &sid, "second");
    assert_eq!(code, 502, "{v}");
    assert_eq!(status(&app, &parent, &sid)["status"], "auth_required");
    let s = session(&app, &sid);
    app.ok(
        "POST",
        &format!("/v1/acp/sessions/{sid}/authenticate"),
        json!({"methodId": s["authMethods"][0]["id"]}),
    );
    wait(|| session(&app, &sid)["state"] == "ready");
    let s = status(&app, &parent, &sid);
    assert_eq!(
        (&s["status"], &s["done"]),
        (&json!("failed"), &json!(true)),
        "{s}"
    );
    assert!(s["error"].as_str().unwrap().contains("send it again"));
}

#[test]
fn a_slow_start_that_ends_in_a_sign_in_can_still_be_signed_in() {
    let app = slow(
        "acpd-slowsign",
        "--slow-load --auth-if",
        json!({"autoConcurrency": 0}),
    );
    let parent = root(&app, "claude", "boss");
    let (code, v) = delegate(&app, &parent, "first");
    assert_eq!(code, 201, "{v}");
    let sid = v["id"].as_str().unwrap().to_string();
    finished(&app, &parent, &sid);
    wait(|| session(&app, &sid)["state"] == "stopped");
    std::fs::write(app.fx.wt.join("stub-auth"), "").unwrap();
    let (code, v) = message(&app, &parent, &sid, "second");
    assert_eq!((code, &v["delivered"]), (200, &json!(false)), "{v}");
    std::fs::write(app.fx.wt.join("stub-go"), "").unwrap();
    wait(|| status(&app, &parent, &sid)["done"] == true);
    assert_eq!(status(&app, &parent, &sid)["status"], "auth_required");
    let methods = session(&app, &sid)["authMethods"].clone();
    app.ok(
        "POST",
        &format!("/v1/acp/sessions/{sid}/authenticate"),
        json!({"methodId": methods[0]["id"]}),
    );
    wait(|| session(&app, &sid)["state"] == "ready");
    assert_eq!(status(&app, &parent, &sid)["status"], "failed");
}

#[test]
fn a_message_to_a_read_only_child_that_is_working_leaves_its_turn_alone() {
    let app = app(
        "acpd-ro-busy",
        "",
        json!({"autoConcurrency": 0, "startArgs": ["--permission-mode", "plan"]}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "slow one");
    let sid = v["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["state"] == "busy");
    let at = std::time::Instant::now();
    let (code, v) = message(&app, &parent, &sid, "more");
    assert!(at.elapsed().as_secs() < 5, "{:?}", at.elapsed());
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("already working"));
    assert_eq!(session(&app, &sid)["state"], "busy");
}

#[test]
fn a_delegation_that_failed_to_start_does_not_hold_back_an_update() {
    let app = slow("acpd-upgrade", "--ask-first", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "say hi");
    let sid = v["id"].as_str().unwrap().to_string();
    let v = app.ok("POST", "/v1/upgrade", json!({"path": bin(), "force": true}));
    assert_eq!(v["waiting"], 1, "{v}");
    kill_agent(&app);
    wait(|| session(&app, &sid)["state"] == "failed");
    wait_for(|| common::version(&app.fx.sock).filter(|v| v["epoch"] == 1));
}

#[test]
fn a_child_whose_agent_exits_after_its_answer_has_not_failed() {
    let app = app("acpd-exited", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "say hi");
    let sid = v["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["stopReason"] == "end_turn");
    kill_agent(&app);
    wait(|| session(&app, &sid)["state"] == "stopped");
    let s = status(&app, &parent, &sid);
    assert_eq!(
        (&s["status"], &s["error"], &s["lastMessage"]),
        (&json!("stopped"), &Value::Null, &json!("echo: say hi"))
    );
}

#[test]
fn two_messages_at_once_to_a_stopped_child_never_stop_each_other() {
    let app = app("acpd-twice", "", json!({"autoConcurrency": 0}));
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "say hi");
    let sid = v["id"].as_str().unwrap().to_string();
    for _ in 0..6 {
        finished(&app, &parent, &sid);
        wait(|| session(&app, &sid)["state"] == "stopped");
        let sent = std::thread::scope(|s| {
            let both = [(); 2].map(|_| s.spawn(|| message(&app, &parent, &sid, "again").0));
            both.map(|t| t.join().unwrap())
        });
        assert!(sent.contains(&200), "{sent:?}");
        assert!(sent.iter().all(|c| matches!(c, 200 | 409)), "{sent:?}");
        let s = finished(&app, &parent, &sid);
        assert_eq!(s["stopReason"], "end_turn", "{s}");
        assert_eq!(s["lastMessage"], "echo: again", "{s}");
    }
}

#[test]
fn an_agent_that_has_to_ask_cannot_prompt_a_session_that_does_not() {
    let app = app("acpd-level", "", json!({"autoConcurrency": 0}));
    app.ok(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": "claude", "autoApprove": false}),
    );
    let from = root(&app, "claude", "asks");
    let s = app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": app.fx.wt.to_string_lossy()}),
    );
    let sid = s["id"].as_str().unwrap().to_string();
    wait(|| session(&app, &sid)["state"] == "ready");
    let mode = |m: &str| {
        app.ok(
            "POST",
            &format!("/v1/acp/sessions/{sid}/config"),
            json!({ "modeId": m }),
        );
        wait(|| session(&app, &sid)["modes"]["currentModeId"] == m);
    };
    let send = || {
        app.req(
            "POST",
            &format!("/v1/tasks/{sid}/messages"),
            json!({"from": from, "body": "do it"}),
        )
    };
    mode("bypassPermissions");
    let (code, v) = send();
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("fewer approvals"));
    mode("default");
    let (code, v) = send();
    assert_eq!(code, 201, "{v}");
}

#[test]
fn a_slow_start_that_fails_is_reported_when_the_parent_asks() {
    let app = slow(
        "acpd-slowfail",
        "--ask-first --no-modes",
        json!({"autoConcurrency": 0}),
    );
    let parent = root(&app, "claude", "boss");
    let (_, v) = delegate(&app, &parent, "say hi");
    let sid = v["id"].as_str().unwrap().to_string();
    kill_agent(&app);
    let s = finished(&app, &parent, &sid);
    assert_eq!(s["status"], "failed", "{s}");
    assert!(s["error"].as_str().is_some_and(|e| !e.is_empty()), "{s}");
}
