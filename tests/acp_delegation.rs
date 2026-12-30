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
