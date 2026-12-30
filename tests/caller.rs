#![cfg(unix)]

mod common;

use common::{bin, read_until, send, wait, wait_for, App};
use serde_json::{json, Value};

struct Agent<'a> {
    app: &'a App,
    task: String,
    term: String,
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn agent<'a>(app: &'a App, title: &str) -> Agent<'a> {
    let wt = app.fx.wt.to_string_lossy();
    let body = json!({"title": title, "project": wt, "agent": "claude"});
    let task = id(&app.ok("POST", "/v1/tasks", body));
    let t = app.ok("POST", &format!("/v1/tasks/{task}/start"), json!({}));
    let term = t["termId"].as_str().unwrap().to_string();
    let mut ws = app.ws(&term);
    read_until(&mut ws, "got: ");
    Agent { app, task, term }
}

fn run_in(app: &App, term: &str, lead: &str, script: &str) -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = app.fx.base.join(format!("run-{n}"));
    let (sh, out, done) = (
        base.with_extension("sh"),
        base.with_extension("out"),
        base.with_extension("done"),
    );
    let text = format!("{script}\n");
    std::fs::write(&sh, text).unwrap();
    let mut ws = app.ws(term);
    let line = format!(
        "{lead}sh {} > {} 2>&1; mv {1} {}\r",
        sh.display(),
        out.display(),
        done.display()
    );
    send(&mut ws, &line);
    wait(|| done.exists());
    std::fs::read_to_string(done).unwrap()
}

fn curl(app: &App, method: &str, target: &str, body: &str) -> String {
    format!(
        "curl -s -m 10 -w '\\n%{{http_code}}' --unix-socket '{}' -X {method} -H 'Content-Type: application/json' --data-raw '{body}' 'http://d{target}'",
        app.fx.sock.display()
    )
}

fn answer(out: &str) -> (u16, Value) {
    let (body, code) = out.trim().rsplit_once('\n').unwrap_or(("", out.trim()));
    (
        code.parse().unwrap_or_else(|_| panic!("{out}")),
        serde_json::from_str(body).unwrap_or(Value::Null),
    )
}

impl Agent<'_> {
    fn sends(&self, method: &str, target: &str, body: Value) -> (u16, Value) {
        let script = curl(self.app, method, target, &body.to_string());
        answer(&run_in(self.app, &self.term, "run ", &script))
    }
}

fn is_refused(r: (u16, Value), what: &str) {
    assert_eq!(r.0, 403, "{what}: {}", r.1);
    let e = r.1["error"].as_str().unwrap_or_default();
    assert!(e.contains("Do not retry"), "{what}: {e}");
}

#[test]
fn an_agent_uses_its_own_task_and_leaves_the_rest_to_the_user() {
    let app = App::new("caller", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let other = id(&app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Other", "project": wt}),
    ));

    for (m, t, b) in [
        (
            "POST",
            "/v1/terms".into(),
            json!({"cwd": wt, "cmd": ["/bin/sh"]}),
        ),
        ("GET", format!("/v1/terms/{}/io", a.term), Value::Null),
        (
            "PUT",
            "/v1/tasks/agent-tasks".into(),
            json!({"enabled": false}),
        ),
        (
            "POST",
            format!("/v1/tasks/{}/review", a.task),
            json!({"action": "approve"}),
        ),
        (
            "POST",
            "/v1/upgrade".into(),
            json!({"path": bin(), "force": true}),
        ),
        (
            "POST",
            format!("/v1/tasks/{other}/votes"),
            json!({"from": other, "approve": true, "reason": "ok"}),
        ),
        (
            "POST",
            format!("/v1/tasks/{other}/messages"),
            json!({"from": other, "body": "hi"}),
        ),
        (
            "PATCH",
            format!("/v1/tasks/{other}"),
            json!({"urgent": true}),
        ),
    ] {
        is_refused(a.sends(m, &t, b), &format!("{m} {t}"));
    }

    let (code, v) = a.sends(
        "POST",
        &format!("/v1/tasks/{other}/messages"),
        json!({"body": "hi"}),
    );
    assert_eq!(code, 201, "{v}");
    let got = app.ok("GET", &format!("/v1/tasks/{other}/messages"), Value::Null);
    assert_eq!(got[0]["from"], a.task.as_str(), "{got}");

    let (code, v) = a.sends(
        "POST",
        "/v1/tasks",
        json!({"title": "Found", "project": wt}),
    );
    assert_eq!(code, 201, "{v}");
    assert_eq!(
        (v["origin"].as_str(), v["parentId"].as_str()),
        (Some("agent"), Some(a.task.as_str()))
    );

    let tool = format!(
        "'{}' tool set_task_status '{{\"status\": \"in_testing\"}}'; echo \"exit $?\"",
        bin()
    );
    let out = run_in(&app, &a.term, "run ", &tool);
    assert!(out.contains("exit 0"), "{out}");
    wait(|| app.task(&a.task)["status"] == "in_testing");
}

#[test]
fn a_process_the_agent_left_behind_is_still_the_agent() {
    let app = App::new("caller-bg", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    let base = app.fx.base.join("late");
    let ask = curl(
        &app,
        "PUT",
        "/v1/tasks/agent-tasks",
        r#"{"enabled": false}"#,
    );
    let script = format!(
        "(sleep 1; {ask} > {0}; mv {0} {0}.done) > /dev/null 2>&1 &",
        base.display()
    );
    run_in(&app, &a.term, "run ", &script);
    let done = base.with_extension("done");
    wait(|| done.exists());
    is_refused(
        answer(&std::fs::read_to_string(done).unwrap()),
        "background",
    );
}

#[test]
fn the_user_and_their_own_terminals_are_not_limited() {
    let app = App::new("caller-user", json!({"autoConcurrency": 0}));
    let _a = agent(&app, "Mine");
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let term = id(&app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/sh"], "cols": 200, "rows": 24}),
    ));
    let ask = curl(
        &app,
        "PUT",
        "/v1/tasks/agent-tasks",
        r#"{"enabled": false}"#,
    );
    assert_eq!(answer(&run_in(&app, &term, "", &ask)).0, 200);
    let (code, v) = app.req("PUT", "/v1/tasks/agent-tasks", json!({"enabled": true}));
    assert_eq!(code, 200, "{v}");
}

#[test]
fn a_running_agent_keeps_its_tools_and_its_limits_across_a_hot_upgrade() {
    let app = App::new("caller-up", json!({"autoConcurrency": 0}));
    let a = agent(&app, "Mine");
    app.ok("POST", "/v1/upgrade", json!({"path": bin(), "force": true}));
    wait_for(|| {
        let (code, v) = app.req("GET", "/v1/version", Value::Null);
        (code == 200 && v["epoch"] == 1).then_some(())
    });
    is_refused(
        a.sends("PUT", "/v1/tasks/agent-tasks", json!({"enabled": false})),
        "after the upgrade",
    );
    let (code, v) = a.sends(
        "PATCH",
        &format!("/v1/tasks/{}", a.task),
        json!({"progress": {"done": 1, "total": 2}}),
    );
    assert_eq!(code, 200, "{v}");
}
