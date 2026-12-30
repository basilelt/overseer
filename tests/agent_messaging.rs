mod common;

use common::{git, App};
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn second_repo(app: &App) -> String {
    let dir = app.fx.base.join("other");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.email", "dev@example.com"]);
    git(&dir, &["config", "user.name", "Dev"]);
    std::fs::write(dir.join("b.txt"), "two\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir.canonicalize().unwrap().to_string_lossy().into_owned()
}

fn task(app: &App, title: &str, project: &str, parent: Option<&str>) -> String {
    let mut b = json!({"title": title, "project": project});
    if let Some(p) = parent {
        b["parentId"] = json!(p);
    }
    id(&app.ok("POST", "/v1/tasks", b))
}

fn send(app: &App, to: &str, from: Option<&str>) -> (u16, Value) {
    app.req(
        "POST",
        &format!("/v1/tasks/{to}/messages"),
        json!({"body": "hello", "from": from}),
    )
}

#[test]
fn the_retired_switch_has_no_route_any_more() {
    let app = App::new("msg-switch", json!({"autoConcurrency": 0}));
    for m in ["GET", "PUT"] {
        let (code, _) = app.req(m, "/v1/tasks/agent-messaging", json!({"enabled": false}));
        assert_eq!(code, 404, "{m}");
    }
}

#[test]
fn agents_message_their_own_project_but_not_another() {
    let app = App::new("msg-project", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let other = second_repo(&app);
    let (a, b) = (task(&app, "A", &wt, None), task(&app, "B", &wt, None));
    let far = task(&app, "Far", &other, None);
    let (code, v) = send(&app, &b, Some(&a));
    assert_eq!(code, 201, "{v}");
    assert_eq!(v["from"], a.as_str());
    let (code, v) = send(&app, &far, Some(&a));
    assert_eq!(code, 403);
    assert!(
        v["error"].as_str().unwrap().contains("another project"),
        "{v}"
    );
    let (code, _) = send(&app, &a, Some(&far));
    assert_eq!(code, 403);
    assert_eq!(send(&app, &far, None).0, 201);
    let msgs = app.ok("GET", &format!("/v1/tasks/{far}/messages"), Value::Null);
    assert_eq!(msgs.as_array().unwrap().len(), 1);
}

#[test]
fn agents_message_each_other_with_no_switch_involved() {
    let app = App::new("msg-purge", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let (a, b) = (task(&app, "A", &wt, None), task(&app, "B", &wt, None));
    assert_eq!(send(&app, &b, Some(&a)).0, 201);
    assert_eq!(send(&app, &a, Some(&b)).0, 201);
}
