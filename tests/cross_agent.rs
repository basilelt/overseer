mod common;

use common::{wait_for, App};
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn child(app: &App, wt: &str, parent: &str, title: &str, agent: &str) -> (u16, Value) {
    app.req(
        "POST",
        "/v1/tasks",
        json!({"title": title, "project": wt, "parentId": parent, "origin": "agent", "agent": agent, "status": "auto"}),
    )
}

fn task(app: &App, id: &str) -> Value {
    app.ok("GET", &format!("/v1/tasks/{id}"), Value::Null)
}

#[test]
fn delegation_is_limited_in_depth() {
    let app = App::new("xa-depth", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let mut parent = id(&app.ok("POST", "/v1/tasks", json!({"title": "root", "project": wt})));
    for level in 1..=3 {
        let (code, v) = child(&app, &wt, &parent, &format!("l{level}"), "codex");
        assert_eq!(code, 201, "level {level}: {v}");
        parent = id(&v);
    }
    let (code, v) = child(&app, &wt, &parent, "l4", "codex");
    assert_eq!(code, 429, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("3 levels deep"),
        "{v}"
    );
}

#[test]
fn a_task_cannot_run_more_than_eight_delegations_at_once() {
    let app = App::new("xa-fanout", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = id(&app.ok("POST", "/v1/tasks", json!({"title": "root", "project": wt})));
    let mut kids = vec![];
    for i in 0..8 {
        let (code, v) = child(&app, &wt, &root, &format!("k{i}"), "gemini");
        assert_eq!(code, 201, "{v}");
        kids.push(id(&v));
    }
    let (code, v) = child(&app, &wt, &root, "k8", "gemini");
    assert_eq!(code, 429, "{v}");
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{}", kids[0]),
        json!({"status": "completed"}),
    );
    assert_eq!(child(&app, &wt, &root, "k8", "gemini").0, 201);
    let user = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "u", "project": wt, "parentId": root}),
    );
    assert_eq!(user.0, 201, "user-made subtasks are not limited");
}

#[test]
fn only_an_ancestor_cancels_a_delegated_task_and_what_it_started() {
    let app = App::new("xa-cancel", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = id(&app.ok("POST", "/v1/tasks", json!({"title": "root", "project": wt})));
    let other = id(&app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "other", "project": wt}),
    ));
    let a = id(&child(&app, &wt, &root, "a", "codex").1);
    let b = id(&child(&app, &wt, &a, "b", "gemini").1);
    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{a}/cancel"),
        json!({"from": other}),
    );
    assert_eq!(code, 403, "{v}");
    let (code, _) = app.req("POST", &format!("/v1/tasks/{a}/cancel"), json!({"from": a}));
    assert_eq!(code, 400);
    let (code, _) = app.req(
        "POST",
        &format!("/v1/tasks/{a}/cancel"),
        json!({"from": "nope"}),
    );
    assert_eq!(code, 400);
    let v = app.ok(
        "POST",
        &format!("/v1/tasks/{a}/cancel"),
        json!({"from": root}),
    );
    assert_eq!(
        (v["cancelled"].clone(), v["stopped"].clone()),
        (json!(true), json!(2))
    );
    assert_eq!(task(&app, &a)["status"], "completed");
    assert_eq!(task(&app, &b)["status"], "completed");
    let again = app.ok(
        "POST",
        &format!("/v1/tasks/{a}/cancel"),
        json!({"from": root}),
    );
    assert_eq!(again["cancelled"], false);
}

#[test]
fn a_delegated_task_starts_on_its_agent_and_can_be_messaged_and_cancelled() {
    let app = App::new("xa-live", json!({"autoConcurrency": 2}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "root", "project": wt, "agent": "claude"}),
    );
    let rline = app.ok("POST", &format!("/v1/tasks/{}/start", id(&root)), json!({}))["lineId"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, c) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "part", "project": wt, "parentId": id(&root), "origin": "agent",
               "agent": "claude", "status": "auto"}),
    );
    assert_eq!(code, 201, "{c}");
    let cid = id(&c);
    let started = wait_for(|| {
        let t = task(&app, &cid);
        (t["status"] == "in_progress" && t["lineId"].is_string()).then_some(t)
    });
    assert_eq!(started["agent"], "claude");
    let line = started["lineId"].as_str().unwrap().to_string();
    let path = format!("/v1/lines/{line}/agent-message");
    let (code, v) = app.req("POST", &path, json!({"from": id(&root), "body": "status?"}));
    assert_eq!((code, v["delivered"].clone()), (200, json!(true)), "{v}");
    let (code, _) = app.req("POST", &path, json!({"body": "x"}));
    assert_eq!(code, 400);
    let (code, _) = app.req("POST", &path, json!({"from": id(&root), "body": " "}));
    assert_eq!(code, 400);
    let (code, _) = app.req(
        "POST",
        "/v1/lines/nope/agent-message",
        json!({"from": id(&root), "body": "x"}),
    );
    assert_eq!(code, 404);
    let (code, v) = app.req(
        "POST",
        &format!("/v1/lines/{rline}/agent-message"),
        json!({"from": id(&root), "body": "me"}),
    );
    assert_eq!(code, 400, "{v}");
    let v = app.ok(
        "POST",
        &format!("/v1/tasks/{cid}/cancel"),
        json!({"from": id(&root)}),
    );
    assert_eq!(v["cancelled"], true);
    wait_for(|| (task(&app, &cid)["status"] == "completed").then_some(()));
}

#[test]
fn a_delegation_starts_even_when_its_parent_holds_the_only_slot() {
    let app = App::new("xa-slot", json!({"autoConcurrency": 1}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "root", "project": wt, "agent": "claude"}),
    );
    app.ok("POST", &format!("/v1/tasks/{}/start", id(&root)), json!({}));
    let (code, c) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "part", "project": wt, "parentId": id(&root), "origin": "agent",
               "agent": "codex", "status": "auto"}),
    );
    assert_eq!(code, 201, "{c}");
    let cid = id(&c);
    wait_for(|| (task(&app, &cid)["status"] == "in_progress").then_some(()));
    let other = id(&app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "other", "project": wt, "agent": "gemini", "status": "auto"}),
    ));
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert_eq!(
        task(&app, &other)["status"],
        "auto",
        "unrelated work still waits for a slot"
    );
}

#[test]
fn cancelling_a_finished_task_still_stops_what_it_delegated() {
    let app = App::new("xa-cascade", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = id(&app.ok("POST", "/v1/tasks", json!({"title": "root", "project": wt})));
    let a = id(&child(&app, &wt, &root, "a", "codex").1);
    let b = id(&child(&app, &wt, &a, "b", "gemini").1);
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{a}"),
        json!({"status": "completed"}),
    );
    let v = app.ok(
        "POST",
        &format!("/v1/tasks/{a}/cancel"),
        json!({"from": root}),
    );
    assert_eq!(
        (v["cancelled"].clone(), v["stopped"].clone()),
        (json!(true), json!(1))
    );
    assert_eq!(task(&app, &b)["status"], "completed");
}

#[test]
fn filing_side_tasks_is_never_limited_and_finished_delegations_do_not_count() {
    let app = App::new("xa-filing", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = id(&app.ok("POST", "/v1/tasks", json!({"title": "root", "project": wt})));
    for i in 0..20 {
        let (code, v) = app.req(
            "POST",
            "/v1/tasks",
            json!({"title": format!("f{i}"), "project": wt, "parentId": root, "origin": "agent"}),
        );
        assert_eq!(code, 201, "{v}");
    }
    for i in 0..9 {
        let (code, v) = child(&app, &wt, &root, &format!("k{i}"), "gemini");
        assert_eq!(code, 201, "{i}: {v}");
        app.ok(
            "PATCH",
            &format!("/v1/tasks/{}", id(&v)),
            json!({"status": "in_testing"}),
        );
    }
}

#[test]
fn a_delegation_stays_in_the_callers_project_and_needs_an_installed_agent() {
    let app = App::new("xa-scope", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = id(&app.ok("POST", "/v1/tasks", json!({"title": "root", "project": wt})));
    let other = app.fx.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    common::git(&other, &["init", "-q", "-b", "main"]);
    common::git(&other, &["config", "user.email", "d@e.com"]);
    common::git(&other, &["config", "user.name", "D"]);
    std::fs::write(other.join("a"), "1").unwrap();
    common::git(&other, &["add", "-A"]);
    common::git(&other, &["commit", "-q", "-m", "i"]);
    let (code, v) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "x", "project": other.canonicalize().unwrap(), "parentId": root, "origin": "agent", "agent": "codex"}),
    );
    assert_eq!(code, 400, "{v}");
    assert!(v["error"].as_str().unwrap().contains("own project"), "{v}");
    let (code, v) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "x", "project": wt, "parentId": root, "origin": "agent", "agent": "nope", "status": "auto"}),
    );
    assert_eq!(code, 400, "{v}");
}
