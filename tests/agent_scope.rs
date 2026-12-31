mod common;

use common::{bin, git, mcp, wait, App};
use serde_json::{json, Value};

struct World {
    app: App,
    home: String,
    away: String,
    me: String,
    kid: String,
    far_kid: String,
    peer: String,
    far: String,
    far_line: String,
    near_line: String,
    near_thread: String,
    far_thread: String,
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn repo(app: &App, name: &str) -> String {
    let dir = app.fx.base.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.email", "dev@example.com"]);
    git(&dir, &["config", "user.name", "Dev"]);
    std::fs::write(dir.join("b.txt"), "two\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    std::fs::write(dir.join("b.txt"), "three\n").unwrap();
    dir.canonicalize().unwrap().to_string_lossy().into_owned()
}

fn task(app: &App, title: &str, project: &str, parent: Option<&str>) -> String {
    let mut b = json!({"title": title, "project": project});
    if let Some(p) = parent {
        b["parentId"] = json!(p);
        b["origin"] = json!("agent");
    }
    id(&app.ok("POST", "/v1/tasks", b))
}

fn run(app: &App, task: &str) -> String {
    let t = app.ok(
        "POST",
        &format!("/v1/tasks/{task}/start"),
        json!({"inPlace": true}),
    );
    let line = t["lineId"].as_str().unwrap().to_string();
    wait(|| {
        app.ok("GET", "/v1/lines?all=true", Value::Null)
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["line"]["id"] == line.as_str())
    });
    line
}

fn thread(app: &App, worktree: &str) -> String {
    let t = app.ok(
        "POST",
        "/v1/review/comments",
        json!({"worktree": worktree, "path": "b.txt", "line": 1, "body": "why?"}),
    );
    let db = rusqlite::Connection::open(app.fx.state.join("overseer.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute(
        "UPDATE review_threads SET status = 'sent', sent = 1 WHERE id = ?1",
        [t["id"].as_str().unwrap()],
    )
    .unwrap();
    id(&t)
}

fn world(tag: &str) -> World {
    let goose = format!("{} acp-stub", bin());
    let app = App::with_env(
        tag,
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_ACP_GOOSE", goose.as_str())],
    );
    let (home, away) = (repo(&app, "home-app"), repo(&app, "away-app"));
    let me = task(&app, "Mine", &home, None);
    let kid = task(&app, "Kid", &home, Some(&me));
    let far_kid = task(&app, "Far kid", &away, Some(&me));
    let peer = task(&app, "Peer", &home, None);
    let far = task(&app, "Far", &away, None);
    let near_line = run(&app, &me);
    let far_line = run(&app, &far);
    let near_thread = thread(&app, &home);
    let far_thread = thread(&app, &away);
    World {
        app,
        home,
        away,
        me,
        kid,
        far_kid,
        peer,
        far,
        far_line,
        near_line,
        near_thread,
        far_thread,
    }
}

fn call(app: &App, own: Option<&str>, name: &str, args: Value) -> (bool, Value, String) {
    let out = mcp(
        app,
        own,
        &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                 "params": {"name": name, "arguments": args}})],
    );
    let r = out[0]["result"].clone();
    (
        r["isError"] == false,
        r["structuredContent"].clone(),
        r["content"][0]["text"].as_str().unwrap().to_string(),
    )
}

fn far_calls(w: &World) -> Vec<(&'static str, Value)> {
    vec![
        ("get_task", json!({"id": w.far})),
        ("await_task", json!({"id": w.far, "timeoutSeconds": 0})),
        ("read_messages", json!({"id": w.far})),
        ("find_overlaps", json!({"id": w.far})),
        ("list_proofs", json!({"id": w.far})),
        ("get_session_brief", json!({"id": w.far_line})),
        ("list_sessions", json!({"project": w.away})),
        ("list_worktrees", json!({"project": w.away})),
        ("list_review_comments", json!({"worktree": w.away})),
        (
            "set_task_dependencies",
            json!({"taskId": w.far, "dependsOn": []}),
        ),
        ("prioritize_task", json!({"id": w.far, "urgent": true})),
        (
            "update_task_progress",
            json!({"id": w.far, "done": 1, "total": 2}),
        ),
        (
            "resolve_review_comment",
            json!({"id": w.far_thread, "note": "done"}),
        ),
    ]
}

fn refused(app: &App, own: &str, calls: &[(&str, Value)]) {
    for (name, args) in calls {
        let (ok, _, text) = call(app, Some(own), name, args.clone());
        assert!(!ok && text.contains("403"), "{name}: {text}");
        assert!(text.contains("Do not retry"), "{name}: {text}");
    }
}

fn allowed(app: &App, own: Option<&str>, calls: &[(&str, Value)]) {
    for (name, args) in calls {
        let (ok, _, text) = call(app, own, name, args.clone());
        assert!(ok || text.contains("no transcript"), "{name}: {text}");
    }
}

fn ids(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect()
}

#[test]
fn an_agent_reads_its_project_and_changes_its_own_tasks() {
    let w = world("scope-task");
    let app = &w.app;
    refused(app, &w.me, &far_calls(&w));
    refused(app, &w.peer, &[("list_tasks", json!({"project": w.away}))]);
    refused(
        app,
        &w.me,
        &[
            ("prioritize_task", json!({"id": w.peer, "urgent": true})),
            (
                "set_task_dependencies",
                json!({"taskId": w.peer, "dependsOn": []}),
            ),
            (
                "update_task_progress",
                json!({"id": w.peer, "done": 1, "total": 2}),
            ),
        ],
    );
    assert_ne!(app.task(&w.far)["urgent"], json!(true));
    assert!(app.task(&w.far)["progress"].is_null());
    let far = app.ok(
        "GET",
        &format!("/v1/review/comments?worktree={}", w.away),
        Value::Null,
    );
    assert_eq!(far[0]["status"], "sent", "{far}");

    allowed(
        app,
        Some(&w.me),
        &[
            ("get_task", json!({"id": w.peer})),
            ("get_task", json!({"id": w.far_kid})),
            ("await_task", json!({"id": w.kid, "timeoutSeconds": 0})),
            ("read_messages", json!({"id": w.peer})),
            ("read_messages", json!({})),
            ("find_overlaps", json!({})),
            ("list_proofs", json!({"id": w.peer})),
            ("get_session_brief", json!({"id": w.near_line})),
            ("list_worktrees", json!({"project": w.home})),
            ("prioritize_task", json!({"id": w.me, "urgent": true})),
            ("prioritize_task", json!({"id": w.kid, "urgent": true})),
            (
                "prioritize_task",
                json!({"id": w.far_kid, "important": true}),
            ),
            (
                "set_task_dependencies",
                json!({"taskId": w.kid, "dependsOn": [w.peer]}),
            ),
            ("update_task_progress", json!({"done": 1, "total": 2})),
        ],
    );
    assert_eq!(app.task(&w.kid)["urgent"], json!(true));

    let (_, v, _) = call(app, Some(&w.me), "list_tasks", json!({"project": w.away}));
    assert_eq!(ids(&v["tasks"]), [w.far_kid.as_str()], "{v}");
    let (_, v, _) = call(app, Some(&w.me), "list_tasks", json!({}));
    let mine = ids(&v["tasks"]);
    assert!(mine.contains(&w.peer.as_str()) && !mine.contains(&w.far.as_str()));
    let (_, v, _) = call(app, Some(&w.me), "list_sessions", json!({}));
    assert_eq!(ids(&v["sessions"]), [w.near_line.as_str()], "{v}");
    let (_, v, _) = call(app, Some(&w.me), "list_projects", json!({}));
    let paths: Vec<_> = v["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, [w.home.as_str()]);

    let (_, v, text) = call(app, Some(&w.me), "list_review_comments", json!({}));
    assert_eq!(ids(&v["threads"]), [w.near_thread.as_str()], "{text}");
    allowed(
        app,
        Some(&w.me),
        &[(
            "resolve_review_comment",
            json!({"id": w.near_thread, "note": "done"}),
        )],
    );
}

#[test]
fn the_layout_an_agent_reads_is_the_one_of_its_project() {
    let w = world("scope-layout");
    let app = &w.app;
    let folder = |name: &str| id(&app.ok("POST", "/v1/folders", json!({"name": name})));
    let (near, far) = (folder("near"), folder("far"));
    for (path, folder) in [(&w.home, &near), (&w.away, &far)] {
        let all = app.ok("GET", "/v1/workspaces", Value::Null);
        let found = all
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["path"] == path.as_str())
            .map(id);
        let ws =
            found.unwrap_or_else(|| id(&app.ok("POST", "/v1/workspaces", json!({"path": path}))));
        app.ok(
            "PATCH",
            &format!("/v1/workspaces/{ws}"),
            json!({"folderId": folder}),
        );
    }
    app.ok(
        "POST",
        "/v1/groups",
        json!({"name": "both", "members": [format!("line:{}", w.near_line), format!("line:{}", w.far_line)]}),
    );
    app.ok(
        "POST",
        "/v1/groups",
        json!({"name": "away", "members": [format!("line:{}", w.far_line)]}),
    );
    let (_, v, _) = call(app, Some(&w.me), "list_layout", json!({}));
    assert_eq!(v["workspaces"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["workspaces"][0]["path"], w.home.as_str());
    assert_eq!(ids(&v["folders"]), [near.as_str()]);
    assert_eq!(v["groups"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(
        v["groups"][0]["members"],
        json!([format!("line:{}", w.near_line)])
    );
    let (_, v, _) = call(app, None, "list_layout", json!({}));
    assert_eq!(v["groups"].as_array().unwrap().len(), 2, "{v}");
}

#[test]
fn an_acp_session_is_held_to_its_own_project() {
    let w = world("scope-acp");
    let app = &w.app;
    let sid = id(&app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": w.home}),
    ));
    refused(app, &sid, &far_calls(&w));
    let kid = task(app, "Acp kid", &w.home, Some(&sid));
    allowed(
        app,
        Some(&sid),
        &[
            ("get_task", json!({"id": w.peer})),
            ("prioritize_task", json!({"id": kid, "urgent": true})),
            ("list_review_comments", json!({"worktree": w.home})),
            (
                "resolve_review_comment",
                json!({"id": w.near_thread, "note": "done"}),
            ),
        ],
    );
}

fn delivered_thread(app: &App, worktree: &str, line: &str) -> String {
    let edit = json!({"type": "assistant", "timestamp": "2026-01-01T00:00:00Z", "message": {
        "id": "m1", "role": "assistant", "content": [{"type": "tool_use", "id": "t1", "name": "Edit",
        "input": {"file_path": format!("{worktree}/b.txt"), "old_string": "1", "new_string": "2"}}]}});
    let projects = app.fx.base.join("home/.claude/projects");
    let mut found = None;
    wait(|| {
        found = std::fs::read_dir(&projects)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|d| d.file_name().to_string_lossy().ends_with("home-app"))
            .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
            .map(|f| f.path())
            .next();
        found.is_some()
    });
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(found.unwrap())
        .unwrap();
    std::io::Write::write_all(&mut f, format!("{edit}\n").as_bytes()).unwrap();
    let mut thread = String::new();
    wait(|| {
        let t = app.ok(
            "POST",
            "/v1/review/comments",
            json!({"worktree": worktree, "path": "b.txt", "line": 1, "body": "why?"}),
        );
        thread = id(&t);
        app.ok(
            "POST",
            "/v1/review/submit",
            json!({"worktree": worktree, "kind": "comment"}),
        );
        let db = rusqlite::Connection::open(app.fx.state.join("overseer.db")).unwrap();
        db.query_row(
            "SELECT line_id FROM review_deliveries WHERE threads LIKE ?1",
            [format!("%{thread}%")],
            |r| r.get::<_, Option<String>>(0),
        )
        .unwrap()
        .as_deref()
            == Some(line)
    });
    thread
}

fn answers_what_it_was_sent(w: &World, worktree: &str) {
    let app = &w.app;
    let sent = delivered_thread(app, worktree, &w.near_line);
    for args in [json!({"worktree": worktree}), json!({})] {
        let (ok, v, text) = call(app, Some(&w.me), "list_review_comments", args);
        assert!(ok && ids(&v["threads"]).contains(&sent.as_str()), "{text}");
    }
    let answer = json!({"id": sent, "note": "done"});
    refused(app, &w.peer, &[("resolve_review_comment", answer.clone())]);
    allowed(app, Some(&w.me), &[("resolve_review_comment", answer)]);
}

#[test]
fn an_agent_answers_comments_on_a_sibling_worktree_that_were_sent_to_it() {
    let w = world("scope-sibling");
    let side = w.app.fx.base.join("side");
    let home = std::path::Path::new(&w.home);
    git(
        home,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            side.to_str().unwrap(),
        ],
    );
    std::fs::write(side.join("b.txt"), "three\n").unwrap();
    let side = side.canonicalize().unwrap();
    answers_what_it_was_sent(&w, side.to_str().unwrap());
}

#[test]
fn an_agent_answers_comments_on_another_repository_that_were_sent_to_it() {
    let w = world("scope-other");
    let other = repo(&w.app, "other-app");
    task(&w.app, "Known", &other, None);
    answers_what_it_was_sent(&w, &other);
}

#[test]
fn an_acp_session_in_a_subfolder_answers_the_comments_of_its_worktree() {
    let w = world("scope-acp-sub");
    let app = &w.app;
    let sub = std::path::Path::new(&w.home).join("packages/a");
    std::fs::create_dir_all(&sub).unwrap();
    let sid = id(&app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": sub}),
    ));
    refused(app, &sid, &far_calls(&w));
    allowed(
        app,
        Some(&sid),
        &[
            ("list_review_comments", json!({"worktree": w.home})),
            (
                "resolve_review_comment",
                json!({"id": w.near_thread, "note": "done"}),
            ),
        ],
    );
}

#[test]
fn organizers_and_callers_without_a_task_see_every_project() {
    let w = world("scope-full");
    let app = &w.app;
    let started = app.ok("POST", "/v1/tasks/organize", json!({"project": w.home}));
    let organizer = id(&started["started"][0]);
    let configurator =
        id(&app.ok("POST", "/v1/organize/start", json!({"agent": "claude"}))["task"]);
    let reads = |c: &(&str, Value)| {
        !matches!(
            c.0,
            "set_task_dependencies" | "prioritize_task" | "resolve_review_comment"
        )
    };
    let far = far_calls(&w);
    let far_reads: Vec<_> = far.iter().filter(|c| reads(c)).cloned().collect();
    allowed(app, Some(&organizer), &far);
    allowed(app, Some(&configurator), &far_reads);
    allowed(app, None, &far);
    for own in [Some(configurator.as_str()), None] {
        let (_, v, _) = call(app, own, "list_projects", json!({}));
        assert!(v["projects"].as_array().unwrap().len() >= 2, "{v}");
    }
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{}", w.far),
        json!({"important": true}),
    );
    let (code, v) = app.req(
        "PATCH",
        &format!("/v1/tasks/{}", w.far),
        json!({"important": true, "from": "nobody"}),
    );
    assert_eq!(code, 400, "{v}");
}

#[test]
fn an_agent_answers_comments_that_were_sent_to_a_later_session_of_its_own() {
    let w = world("scope-later");
    let side = w.app.fx.base.join("side");
    let home = std::path::Path::new(&w.home);
    let to = side.to_str().unwrap();
    git(home, &["worktree", "add", "-q", "-b", "side", to]);
    std::fs::write(side.join("b.txt"), "three\n").unwrap();
    let side = side.canonicalize().unwrap();
    let sent = delivered_thread(&w.app, side.to_str().unwrap(), &w.near_line);
    let db = rusqlite::Connection::open(w.app.fx.state.join("overseer.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
    db.execute_batch(&format!(
        "CREATE TEMP TABLE later AS SELECT * FROM lines WHERE id = '{line}';
         UPDATE later SET id = 'later', session_id = 'later-session', session_now = NULL;
         INSERT INTO lines SELECT * FROM later;
         UPDATE review_threads SET line_id = 'later' WHERE id = '{sent}';
         UPDATE review_deliveries SET line_id = 'later', task_id = NULL;",
        line = w.near_line
    ))
    .unwrap();
    let answer = json!({"id": sent, "note": "done"});
    refused(&w.app, &w.me, &[("resolve_review_comment", answer.clone())]);
    let belongs = |session: &str| {
        db.execute(
            "INSERT INTO session_home (agent, session_id, task_id, launch_args)
             SELECT agent, ?2, ?1, '[]' FROM lines WHERE id = 'later'",
            [w.me.as_str(), session],
        )
        .unwrap();
    };
    belongs("opened");
    db.execute(
        "UPDATE lines SET session_now = 'opened' WHERE id = 'later'",
        [],
    )
    .unwrap();
    refused(&w.app, &w.me, &[("resolve_review_comment", answer.clone())]);
    belongs("later-session");
    allowed(&w.app, Some(&w.me), &[("resolve_review_comment", answer)]);
}
