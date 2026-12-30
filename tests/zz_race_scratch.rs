mod common;

use common::App;
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

#[test]
fn scratch_cancel_vs_auto_start() {
    let app = App::new("xa-zz-race", json!({"autoConcurrency": 4}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = id(&app.ok("POST", "/v1/tasks", json!({"title": "root", "project": wt})));
    let mk = |t: &str| {
        id(&app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": t, "project": wt, "parentId": root, "origin": "agent", "agent": "codex", "status": "auto"}),
        ))
    };
    let mut bad = vec![];
    for i in 0..24u64 {
        let a = mk(&format!("a{i}"));
        let c = mk(&format!("c{i}"));
        let began = std::time::Instant::now();
        loop {
            let s = app.ok("GET", &format!("/v1/tasks/{a}"), Value::Null);
            if s["status"] != "auto" || began.elapsed().as_millis() > 3000 {
                break;
            }
            if i % 2 == 0 {
                std::thread::yield_now();
            } else {
                break;
            }
        }
        if i % 2 == 1 {
            std::thread::sleep(std::time::Duration::from_millis(i * 40));
        }
        let v = app.ok("POST", &format!("/v1/tasks/{c}/cancel"), json!({"from": root}));
        std::thread::sleep(std::time::Duration::from_millis(2500));
        let s = app.ok("GET", &format!("/v1/tasks/{c}"), Value::Null);
        eprintln!("iter {i}: cancel={v} -> status={} error={} term={}", s["status"], s["error"], s["termId"]);
        if s["status"] != "completed" || s["error"] != "cancelled" {
            bad.push(i);
        }
        app.ok("POST", &format!("/v1/tasks/{a}/cancel"), json!({"from": root}));
        app.ok("POST", &format!("/v1/tasks/{c}/cancel"), json!({"from": root}));
    }
    assert!(bad.is_empty(), "cancelled tasks restarted in iterations {bad:?}");
}

#[test]
fn scratch_filed_task_after_parent_deleted() {
    let app = App::new("xa-zz-gone", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = id(&app.ok("POST", "/v1/tasks", json!({"title": "root", "project": wt})));
    let filed = id(&app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "found a bug", "project": wt, "parentId": root, "origin": "agent", "status": "pending"}),
    ));
    let d = app.req("DELETE", &format!("/v1/tasks/{root}"), Value::Null);
    eprintln!("delete parent: {d:?}");
    let r = app.req("PATCH", &format!("/v1/tasks/{filed}"), json!({"status": "auto"}));
    eprintln!("patch filed->auto: {r:?}");
    let orphan = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "no parent", "project": wt, "origin": "agent", "status": "pending"}),
    );
    eprintln!("create origin agent no parent: {}", orphan.0);
    let r2 = app.req("PATCH", &format!("/v1/tasks/{}", id(&orphan.1)), json!({"status": "auto"}));
    eprintln!("patch orphan->auto: {r2:?}");
    assert_eq!(r.0, 200, "{r:?}");
}
