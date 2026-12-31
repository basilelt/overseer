//! One stored value that can't be read must not hide the other rows.
#![cfg(unix)]
mod common;

use common::{js, wait, App, Fx};
use rusqlite::{params, types::Value as Sql, Connection};
use serde_json::{json, Value};
use std::path::Path;

fn bytes() -> Sql {
    Sql::Blob(vec![0xff, 0x00, 0x7b])
}

fn put(state: &Path, sql: &str, v: &Sql) {
    let db = Connection::open(state.join("overseer.db")).unwrap();
    assert!(db.execute(sql, params![v]).unwrap() > 0, "{sql}");
}

fn count(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}

#[test]
fn a_task_with_an_unreadable_value_is_listed_without_it() {
    let app = App::new("unreadable-tasks", json!({"autoConcurrency": 0}));
    let project = app.fx.wt.to_string_lossy().into_owned();
    let task = |title: &str| {
        let t = json!({"title": title, "project": project, "agent": "claude"});
        app.ok("POST", "/v1/tasks", t)["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (bad, other) = (task("bad"), task("other"));
    let texts = [
        "{bad",
        "\"x\"",
        "5",
        "null",
        "{\"a\":1}",
        "[null]",
        "[[1],{\"b\":2}]",
        "",
        "['a']",
        "[1e999]",
    ];
    let values: Vec<Sql> = texts
        .iter()
        .map(|t| Sql::Text(t.to_string()))
        .chain([bytes()])
        .collect();
    let mut hidden = vec![];
    let mut check = |column: &str, v: &Sql| {
        let sql = format!("UPDATE tasks SET {column} = ?1 WHERE title = 'bad'");
        put(&app.fx.state, &sql, v);
        let (code, list) = app.req("GET", "/v1/tasks", Value::Null);
        if code != 200 || count(&list) != 2 {
            hidden.push(format!("{column} = {v:?}: {code} {list}"));
        }
        put(&app.fx.state, &sql, &Sql::Null);
        list
    };
    for v in &values {
        let list = check("depends_on", v);
        let t = list
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| t["id"] == bad);
        assert!(t.is_none_or(|t| t["dependsOn"] == json!([])), "{v:?}");
    }
    for column in ["progress", "quorum", "votes", "cost"] {
        check(column, &bytes());
    }
    assert_eq!(hidden, Vec::<String>::new());
    let sql = "UPDATE tasks SET depends_on = ?1 WHERE title = 'bad'";
    put(&app.fx.state, sql, &bytes());
    let set = json!({"dependsOn": [other]});
    app.ok("PATCH", &format!("/v1/tasks/{bad}"), set);
    assert_eq!(app.task(&bad)["dependsOn"], json!([other]));
}

#[test]
fn a_session_with_an_unreadable_value_stays_listed_with_the_others() {
    let fx = Fx::new("unreadable-lines", 3);
    let _d = fx.daemon(true);
    let lines = || js(&fx.req("GET", "/v1/lines", "").1);
    wait(|| count(&lines()) == 3);
    let id = lines()[0]["line"]["id"].as_str().unwrap().to_string();
    for column in ["notes", "launch_args"] {
        let sql = format!("UPDATE lines SET {column} = ?1 WHERE id = '{id}'");
        put(&fx.state, &sql, &bytes());
        let (code, v) = fx.req("PUT", &format!("/v1/lines/{id}/pin"), r#"{"pinned":true}"#);
        assert_eq!(code, 200, "{column}: {v}");
        assert_eq!(count(&lines()), 3, "{column}");
        let pinned = || lines()[0]["local"]["pinned"] == true;
        wait(pinned);
    }
    let (code, v) = fx.req(
        "POST",
        &format!("/v1/lines/{id}/notes"),
        r#"{"text":"ask"}"#,
    );
    assert!(code < 300, "{v}");
}

#[test]
fn workspaces_groups_and_proposals_with_an_unreadable_value_stay_listed() {
    let app = App::new("unreadable-more", json!({"autoConcurrency": 0}));
    for name in ["a", "b"] {
        let dir = app.fx.base.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let w = json!({"name": name, "path": dir});
        app.ok("POST", "/v1/workspaces", w);
        app.ok("POST", "/v1/groups", json!({ "name": name }));
        app.ok("POST", "/v1/organize/deterministic", json!({}));
    }
    let tree = || app.ok("GET", "/v1/workspaces", Value::Null);
    let proposals = || app.ok("GET", "/v1/organize/proposals", Value::Null);
    let before = (tree(), proposals());
    for sql in [
        "UPDATE workspaces SET tabs = ?1 WHERE name = 'a'",
        "UPDATE groups SET members = ?1 WHERE name = 'a'",
        "UPDATE proposals SET results = ?1",
        "UPDATE proposals SET body = ?1 WHERE id = (SELECT MIN(id) FROM proposals)",
    ] {
        put(&app.fx.state, sql, &bytes());
    }
    assert_eq!(tree(), before.0);
    assert_eq!(count(&proposals()), count(&before.1));
}

#[test]
fn review_comments_with_an_unreadable_value_stay_listed() {
    let app = App::new("unreadable-review", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    std::fs::write(app.fx.wt.join("new.txt"), "one\ntwo\n").unwrap();
    for line in [1, 2] {
        let c = json!({"worktree": wt, "path": "new.txt", "line": line, "body": "Why?"});
        app.ok("POST", "/v1/review/comments", c);
    }
    let sql = "UPDATE review_threads SET code = ?1 WHERE line = 1";
    put(&app.fx.state, sql, &bytes());
    let url = format!(
        "/v1/review/comments?worktree={}",
        overseer::util::percent_encode(&wt)
    );
    assert_eq!(count(&app.ok("GET", &url, Value::Null)), 2);
}
