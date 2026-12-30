mod common;

use common::{bin, wait, App};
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
