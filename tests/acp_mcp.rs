mod common;

use common::{bin, wait, App};
use serde_json::{json, Value};

fn app(tag: &str, flags: &str) -> App {
    let cmd = format!("{} acp-stub {flags}", bin());
    App::with_env(
        tag,
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_ACP_GOOSE", cmd.as_str())],
    )
}

fn start(app: &App, body: Value) -> String {
    let mut b = body;
    b["agent"] = json!("goose");
    b["cwd"] = json!(app.fx.wt.to_string_lossy());
    let id = app.ok("POST", "/v1/acp/sessions", b)["id"]
        .as_str()
        .unwrap()
        .to_string();
    wait(|| session(app, &id)["state"] == "ready");
    id
}

fn session(app: &App, id: &str) -> Value {
    app.ok("GET", &format!("/v1/acp/sessions/{id}"), Value::Null)
}

fn say(app: &App, id: &str, text: &str) -> String {
    app.ok(
        "POST",
        &format!("/v1/acp/sessions/{id}/prompt?wait=true&timeout=30000"),
        json!({"text": text}),
    );
    session(app, id)["lastReply"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn call(app: &App, id: &str, tool: &str, args: Value) -> (bool, Value) {
    let r = say(app, id, &format!("mcp-call {tool} {args}"));
    let body = r.strip_prefix("mcp:").unwrap_or(&r);
    let (err, text) = body.split_once(':').unwrap_or(("", body));
    (
        err == "false",
        serde_json::from_str(text).unwrap_or(Value::String(text.to_string())),
    )
}

#[test]
fn every_acp_session_gets_the_overseer_mcp_server_with_its_own_identity() {
    let app = app("acpm-id", "");
    let id = start(&app, json!({}));
    let servers: Value = serde_json::from_str(&say(&app, &id, "mcp-servers")).unwrap();
    assert_eq!(servers[0]["name"], "overseer");
    assert_eq!(servers[0]["args"], json!(["mcp"]));
    let env = |k: &str| {
        servers[0]["env"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == k)
            .map(|e| e["value"].as_str().unwrap().to_string())
    };
    assert_eq!(env("OVERSEER_TASK_ID").as_deref(), Some(id.as_str()));
    assert_eq!(
        env("OVERSEER_STATE_DIR").as_deref(),
        Some(app.fx.state.to_str().unwrap())
    );
}

#[test]
fn mcp_can_be_switched_off_per_session() {
    let app = app("acpm-off", "");
    let id = start(&app, json!({"mcp": false}));
    assert_eq!(say(&app, &id, "mcp-servers"), "[]");
}

#[test]
fn an_agent_that_refuses_mcp_servers_still_starts_without_them() {
    let app = app("acpm-refuse", "--no-mcp");
    let id = start(&app, json!({}));
    assert_eq!(say(&app, &id, "mcp-servers"), "[]");
    assert_eq!(say(&app, &id, "hello"), "echo: hello");
}

#[test]
fn an_acp_session_lists_agents_and_delegates_to_another_acp_agent() {
    let app = app("acpm-deleg", "");
    let id = start(&app, json!({}));
    let (ok, agents) = call(&app, &id, "list_agents", json!({}));
    assert!(ok, "{agents}");
    assert!(agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["id"] == "goose" && a["acp"] == true));
    let (ok, d) = call(
        &app,
        &id,
        "delegate_task",
        json!({"agent": "goose", "title": "say hi", "description": "say hi"}),
    );
    assert!(ok, "{d}");
    let child = d["id"]
        .as_str()
        .unwrap()
        .strip_prefix("acp:")
        .unwrap()
        .to_string();
    assert_eq!(session(&app, &child)["parent"], id.as_str());
    let (ok, w) = call(
        &app,
        &id,
        "await_task",
        json!({"id": format!("acp:{child}"), "timeoutSeconds": 20}),
    );
    assert!(ok, "{w}");
    assert_eq!(w["done"], true, "{w}");
    assert_eq!(w["lastMessage"], "echo: say hi\n\nsay hi", "{w}");
}

#[test]
fn an_acp_session_delegates_a_terminal_agent_as_a_child_task_of_its_session() {
    let app = app("acpm-task", "");
    let id = start(&app, json!({}));
    let (ok, d) = call(
        &app,
        &id,
        "delegate_task",
        json!({"agent": "claude", "title": "child work", "description": "do it"}),
    );
    assert!(ok, "{d}");
    let tid = d["id"].as_str().unwrap().to_string();
    let t = app.ok("GET", &format!("/v1/tasks/{tid}"), Value::Null);
    assert_eq!(t["parentId"], id.as_str(), "{t}");
    assert_eq!(t["origin"], "agent");
    assert_eq!(t["agent"], "claude");
    let (ok, c) = call(&app, &id, "cancel_task", json!({"id": tid}));
    assert!(ok, "{c}");
}

#[test]
fn the_delegation_limits_apply_to_acp_sessions() {
    let app = app("acpm-limits", "");
    let id = start(&app, json!({}));
    let other = app.fx.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(&other)
        .status()
        .unwrap()
        .success());
    let (ok, e) = call(
        &app,
        &id,
        "delegate_task",
        json!({"agent": "claude", "title": "t", "description": "d", "project": other.to_string_lossy()}),
    );
    assert!(!ok);
    assert!(e.to_string().contains("own project"), "{e}");
    let (ok, e) = call(
        &app,
        &id,
        "delegate_task",
        json!({"agent": "shell", "title": "t", "description": "d"}),
    );
    assert!(!ok, "{e}");
    for i in 0..8 {
        let (ok, d) = call(
            &app,
            &id,
            "delegate_task",
            json!({"agent": "goose", "title": "slow", "description": format!("slow {i}")}),
        );
        assert!(ok, "child {i}: {d}");
    }
    let (ok, e) = call(
        &app,
        &id,
        "delegate_task",
        json!({"agent": "goose", "title": "slow", "description": "slow 9"}),
    );
    assert!(!ok);
    assert!(e.to_string().contains("8 delegated"), "{e}");
    let (ok, e) = call(&app, &id, "cancel_task", json!({"id": "acp:nonexistent"}));
    assert!(!ok, "{e}");
}

#[test]
fn a_session_cannot_touch_the_children_of_another_session() {
    let app = app("acpm-foreign", "");
    let a = start(&app, json!({}));
    let b = start(&app, json!({}));
    let (_, d) = call(
        &app,
        &a,
        "delegate_task",
        json!({"agent": "goose", "title": "slow", "description": "slow"}),
    );
    let child = d["id"].as_str().unwrap().to_string();
    let (ok, e) = call(&app, &b, "cancel_task", json!({"id": child}));
    assert!(!ok);
    assert!(e.to_string().contains("not one of your"), "{e}");
}

#[test]
fn delegation_depth_is_capped_through_acp_sessions() {
    let app = app("acpm-depth", "");
    let mut cur = start(&app, json!({}));
    for level in 1..=3 {
        let (ok, d) = call(
            &app,
            &cur,
            "delegate_task",
            json!({"agent": "goose", "title": "next", "description": "next"}),
        );
        assert!(ok, "level {level}: {d}");
        let child = d["id"]
            .as_str()
            .unwrap()
            .strip_prefix("acp:")
            .unwrap()
            .to_string();
        wait(|| session(&app, &child)["state"] == "ready");
        cur = child;
    }
    let (ok, e) = call(
        &app,
        &cur,
        "delegate_task",
        json!({"agent": "goose", "title": "deeper", "description": "deeper"}),
    );
    assert!(!ok);
    assert!(e.to_string().contains("3 levels"), "{e}");
}

#[test]
fn a_session_in_plan_mode_hands_a_read_only_cap_to_what_it_delegates() {
    let app = app("acpm-plan", "");
    let id = start(&app, json!({}));
    app.ok(
        "POST",
        &format!("/v1/acp/sessions/{id}/config"),
        json!({"modeId": "plan"}),
    );
    let (ok, d) = call(
        &app,
        &id,
        "delegate_task",
        json!({"agent": "goose", "title": "x", "description": "x"}),
    );
    assert!(ok, "{d}");
    assert_eq!(d["readOnly"], true, "{d}");
}

#[test]
fn cancelling_an_acp_child_stops_what_it_delegated() {
    let app = app("acpm-cascade", "");
    let a = start(&app, json!({}));
    let (_, d) = call(
        &app,
        &a,
        "delegate_task",
        json!({"agent": "goose", "title": "c", "description": "c"}),
    );
    let c = d["id"]
        .as_str()
        .unwrap()
        .strip_prefix("acp:")
        .unwrap()
        .to_string();
    wait(|| session(&app, &c)["state"] == "ready");
    let (_, d) = call(
        &app,
        &c,
        "delegate_task",
        json!({"agent": "goose", "title": "slow", "description": "slow"}),
    );
    let g = d["id"]
        .as_str()
        .unwrap()
        .strip_prefix("acp:")
        .unwrap()
        .to_string();
    let (_, d) = call(
        &app,
        &c,
        "delegate_task",
        json!({"agent": "claude", "title": "t", "description": "t"}),
    );
    let t = d["id"].as_str().unwrap().to_string();
    let (ok, e) = call(&app, &a, "cancel_task", json!({"id": format!("acp:{c}")}));
    assert!(ok, "{e}");
    assert_eq!(session(&app, &g)["state"], "stopped");
    let task = app.ok("GET", &format!("/v1/tasks/{t}"), Value::Null);
    assert_eq!(task["error"], "cancelled", "{task}");
}

#[test]
fn messaging_a_terminal_session_works_from_an_acp_session_id() {
    let app = app("acpm-msg", "");
    let id = start(&app, json!({}));
    let (code, v) = app.req(
        "POST",
        "/v1/lines/nope/agent-message",
        json!({"body": "hi", "from": id}),
    );
    assert_ne!(code, 400, "{v}");
}

#[test]
fn a_reload_that_rejects_the_mcp_server_keeps_the_native_session() {
    let mut app = app("acpm-reload", "--no-mcp");
    let id = start(&app, json!({}));
    assert_eq!(say(&app, &id, "hello"), "echo: hello");
    app.crash_and_restart();
    app.ok("POST", &format!("/v1/acp/sessions/{id}/resume"), json!({}));
    wait(|| session(&app, &id)["state"] == "ready");
    let events = app.ok(
        "GET",
        &format!("/v1/acp/sessions/{id}/events?after=0"),
        Value::Null,
    );
    assert!(!events.to_string().contains("could not reload"), "{events}");
}

#[test]
fn the_depth_cap_survives_a_daemon_restart() {
    let mut app = app("acpm-depth-restart", "");
    let mut cur = start(&app, json!({}));
    for _ in 0..3 {
        let (ok, d) = call(
            &app,
            &cur,
            "delegate_task",
            json!({"agent": "goose", "title": "n", "description": "n"}),
        );
        assert!(ok, "{d}");
        let c = d["id"]
            .as_str()
            .unwrap()
            .strip_prefix("acp:")
            .unwrap()
            .to_string();
        wait(|| {
            let s = session(&app, &c);
            s["state"] == "ready" && s["lastReply"] != ""
        });
        cur = c;
    }
    app.crash_and_restart();
    app.ok("POST", &format!("/v1/acp/sessions/{cur}/resume"), json!({}));
    wait(|| session(&app, &cur)["state"] == "ready");
    let (ok, e) = call(
        &app,
        &cur,
        "delegate_task",
        json!({"agent": "claude", "title": "deep", "description": "deep"}),
    );
    assert!(!ok);
    assert!(e.to_string().contains("3 levels"), "{e}");
}
