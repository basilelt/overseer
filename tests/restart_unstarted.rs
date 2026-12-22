mod common;

use common::{read_until, wait, App};
use serde_json::json;
use std::time::Duration;

#[test]
fn a_task_cut_off_before_its_agent_started_is_started_again_after_a_restart() {
    let mut app = App::with_env(
        "unstarted",
        json!({"autoConcurrency": 0}),
        &[("SB_STUB_BOOT", "6"), ("SB_STUB_LAZY", "1")],
    );
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let log = app.fx.base.join("stub.log");
    let stub = || std::fs::read_to_string(&log).unwrap_or_default();
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "hello there", "description": "", "project": wt}),
    );
    let task = t["id"].as_str().unwrap().to_string();
    let s = app.ok("POST", &format!("/v1/tasks/{task}/start"), json!({}));
    let term = s["termId"].as_str().unwrap().to_string();
    let line = s["lineId"].as_str().unwrap().to_string();
    wait(|| stub().contains("--session-id"));
    let sid = stub()
        .split_whitespace()
        .skip_while(|w| *w != "--session-id")
        .nth(1)
        .unwrap()
        .to_string();
    std::thread::sleep(Duration::from_secs(3));

    app.crash_and_restart();
    wait(|| stub().lines().count() >= 2);
    let relaunch = stub().lines().nth(1).unwrap().to_string();
    assert!(
        relaunch.contains(&format!("--session-id {sid}")),
        "the task starts again on its own session: {relaunch}"
    );
    assert!(!relaunch.contains("--resume"), "{relaunch}");
    let after = app.task(&task);
    assert_eq!(after["status"], "in_progress", "{after}");
    assert_eq!(after["termId"], term.as_str(), "the tab keeps its terminal");
    assert_eq!(after["lineId"], line.as_str(), "no second session line");
    let mut ws = app.ws(&term);
    read_until(&mut ws, "got: hello there");
    let tasks_lines = app.ok("GET", "/v1/lines?all=true", serde_json::Value::Null);
    let of_task = tasks_lines
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["line"]["agentSessionId"] == sid.as_str())
        .count();
    assert_eq!(of_task, 1, "{tasks_lines}");
}
