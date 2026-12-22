mod common;

use common::{read_until, send, wait, App};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

fn drain(ws: &mut WebSocket<std::os::unix::net::UnixStream>, within: Duration) -> String {
    let end = Instant::now() + within;
    let mut got = vec![];
    while Instant::now() < end {
        if let Ok(Message::Binary(b)) = ws.read() {
            got.extend_from_slice(&b);
        }
    }
    String::from_utf8_lossy(&got).into_owned()
}

fn local(app: &App, line: &str, key: &str) -> Value {
    app.ok("GET", "/v1/lines?all=true", Value::Null)
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["line"]["id"] == line)
        .map(|l| l["local"][key].clone())
        .unwrap_or(Value::Null)
}

#[test]
fn a_restart_tells_only_the_agents_caught_mid_turn_to_carry_on() {
    let mut app = App::new("carry-on", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let log = app.fx.base.join("stub.log");
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "busy", "description": "", "project": wt}),
    );
    let task = t["id"].as_str().unwrap().to_string();
    let s = app.ok("POST", &format!("/v1/tasks/{task}/start"), json!({}));
    let busy_term = s["termId"].as_str().unwrap().to_string();
    let busy_line = s["lineId"].as_str().unwrap().to_string();
    wait(|| local(&app, &busy_line, "busy") == true);

    let idle = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "agent": "claude", "cols": 100, "rows": 30}),
    );
    let idle_term = idle["id"].as_str().unwrap().to_string();
    let mut ws = app.ws(&idle_term);
    read_until(&mut ws, "❯");
    send(&mut ws, "busy\r");
    let idle_line = common::wait_for(|| {
        app.ok("GET", "/v1/lines?all=true", Value::Null)
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["local"]["termId"] == idle_term.as_str() && l["local"]["busy"] == true)
            .map(|l| l["line"]["id"].as_str().unwrap().to_string())
    });
    send(&mut ws, "done\r");
    wait(|| local(&app, &idle_line, "busy") == false);
    drop(ws);
    std::thread::sleep(Duration::from_secs(3));

    let before = std::fs::read_to_string(&log).unwrap().lines().count();
    app.crash_and_restart();
    wait(|| std::fs::read_to_string(&log).unwrap().lines().count() >= before + 2);
    let resumed = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        resumed
            .lines()
            .skip(before)
            .filter(|l| l.contains("--resume"))
            .count(),
        2,
        "{resumed}"
    );

    let mut busy = app.ws(&busy_term);
    read_until(
        &mut busy,
        "got: Overseer: the daemon restarted while you were working",
    );
    assert_eq!(app.task(&task)["termId"], busy_term.as_str());
    if cfg!(target_os = "linux") {
        let pid = common::wait_for(|| local(&app, &busy_line, "pid").as_u64());
        let env = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        let env = String::from_utf8_lossy(&env);
        assert!(
            env.split('\0')
                .any(|v| v == format!("OVERSEER_TASK_ID={task}")),
            "the restored task agent keeps its task id"
        );
    }

    let mut idle = app.ws(&idle_term);
    read_until(&mut idle, "❯");
    let screen = drain(&mut idle, Duration::from_secs(3));
    assert!(
        !screen.contains("Overseer:"),
        "an agent that was idle is left alone: {screen}"
    );
}
