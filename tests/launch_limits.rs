mod common;

use common::{read_until, send, strs, wait, wait_for, App};
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn wt(app: &App) -> String {
    app.fx.wt.to_string_lossy().into_owned()
}

fn write_home(app: &App, rel: &str, text: &str) {
    let p = app.fx.base.join("home").join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn asking_root(app: &App, agent: &str) -> Value {
    app.ok(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": agent, "autoApprove": false}),
    );
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "root", "project": wt(app), "agent": agent}),
    );
    app.ok("POST", &format!("/v1/tasks/{}/start", id(&root)), json!({}));
    root
}

fn delegate(app: &App, parent: &str, agent: &str) -> (u16, Value) {
    app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "part", "project": wt(app), "parentId": parent, "origin": "agent",
               "agent": agent, "status": "auto"}),
    )
}

fn started(app: &App, parent: &str, agent: &str) -> Value {
    let (code, v) = delegate(app, parent, agent);
    assert_eq!(code, 201, "{v}");
    wait_for(|| {
        let t = app.task(&id(&v));
        t["termId"].is_string().then_some(t)
    })
}

fn cmd(app: &App, term: &str) -> Vec<String> {
    strs(&app.ok("GET", &format!("/v1/terms/{term}"), Value::Null)["cmd"])
}

fn work(app: &App, term: &str, prompt: &str) {
    let mut ws = app.ws(term);
    read_until(&mut ws, "got: ");
    send(&mut ws, "busy\r");
    read_until(&mut ws, prompt);
}

fn resumed(app: &App, term: &str) -> Vec<String> {
    wait_for(|| {
        let c = cmd(app, term);
        c.iter()
            .any(|a| a == "--resume" || a == "resume")
            .then_some(c)
    })
}

fn has(cmd: &[String], pair: [&str; 2]) -> bool {
    cmd.windows(2).any(|w| w == pair)
}

#[test]
fn a_model_that_looks_like_an_option_is_refused() {
    let app = App::new("ll-model", json!({"autoConcurrency": 0}));
    let new = |model: &str| {
        app.req(
            "POST",
            "/v1/tasks",
            json!({"title": "t", "project": wt(&app), "agent": "codex", "model": model}),
        )
    };
    let (code, v) = new("--yolo");
    assert_eq!(code, 400, "{v}");
    let (code, v) = new("gpt-5.4 mini[fast=true]");
    assert_eq!(code, 201, "{v}");
    let path = format!("/v1/tasks/{}", id(&v));
    let (code, e) = app.req("PATCH", &path, json!({"model": " -c x"}));
    assert_eq!(code, 400, "{e}");
    assert_eq!(app.task(&id(&v))["model"], "gpt-5.4 mini[fast=true]");
    assert_eq!(app.req("PATCH", &path, json!({"model": ""})).0, 200);
}

#[test]
fn a_title_that_starts_with_a_dash_stays_the_prompt() {
    let app = App::new("ll-dash", json!({"autoConcurrency": 0}));
    let log = || std::fs::read_to_string(app.fx.base.join("stub.log")).unwrap_or_default();
    for agent in ["claude", "codex", "gemini"] {
        let t = app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": "--yolo now", "project": wt(&app), "agent": agent}),
        );
        let s = app.ok("POST", &format!("/v1/tasks/{}/start", id(&t)), json!({}));
        if agent == "gemini" {
            wait(|| log().contains("-i  --yolo now"));
        } else {
            let mut ws = app.ws(s["termId"].as_str().unwrap());
            read_until(&mut ws, "got: --yolo now");
        }
        let c = cmd(&app, s["termId"].as_str().unwrap());
        assert!(!c.iter().any(|a| a.contains("--yolo now")), "{c:?}");
    }
}

#[test]
fn a_restart_and_a_resume_keep_the_limits_of_a_delegated_task() {
    let mut app = App::new("ll-ask", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    let claude = started(&app, &id(&root), "claude");
    let codex = started(&app, &id(&root), "codex");
    let opencode = started(&app, &id(&root), "opencode");
    let term = |t: &Value| t["termId"].as_str().unwrap().to_string();
    assert!(!has(
        &cmd(&app, &term(&claude)),
        ["--permission-mode", "default"]
    ));
    work(&app, &term(&claude), "❯");
    work(&app, &term(&codex), "Ask Codex");
    wait(|| app.task(&id(&codex))["lineId"].is_string());
    std::thread::sleep(std::time::Duration::from_secs(3));

    write_home(
        &app,
        ".claude/settings.json",
        r#"{"permissions":{"defaultMode":"bypassPermissions"}}"#,
    );
    write_home(&app, ".codex/config.toml", "approval_policy = \"never\"\n");
    app.crash_and_restart();

    let c = resumed(&app, &term(&claude));
    assert!(has(&c, ["--permission-mode", "default"]), "{c:?}");
    let c = resumed(&app, &term(&codex));
    assert!(has(&c, ["--ask-for-approval", "on-request"]), "{c:?}");
    if cfg!(target_os = "linux") {
        let pid = wait_for(|| {
            let v = app.ok("GET", "/v1/terms", Value::Null);
            v.as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == opencode["termId"])
                .and_then(|t| t["pid"].as_u64())
        });
        let env = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        let env = String::from_utf8_lossy(&env);
        assert!(env.contains("OPENCODE_PERMISSION="), "{env}");
    }

    let line = claude["lineId"].as_str().unwrap();
    app.ok(
        "POST",
        &format!("/v1/terms/{}/kill", term(&claude)),
        json!({"confirm": true}),
    );
    let t = wait_for(|| {
        let (code, t) = app.req(
            "POST",
            &format!("/v1/lines/{line}/resume"),
            json!({"target": "term", "cols": 100, "rows": 30}),
        );
        (code == 201).then_some(t)
    });
    let c = strs(&t["cmd"]);
    assert!(has(&c, ["--permission-mode", "default"]), "{c:?}");
    let c = c.join(" ");
    assert!(c.contains(&id(&claude)), "its own task id: {c}");
    assert!(!c.contains("mcp__overseer__delegate_task"), "{c}");
}

#[test]
fn a_restart_keeps_a_delegated_task_read_only() {
    let mut app = App::new(
        "ll-ro",
        json!({"autoConcurrency": 6, "startArgs": ["--permission-mode", "plan"]}),
    );
    let root = asking_root(&app, "claude");
    let codex = started(&app, &id(&root), "codex");
    let term = codex["termId"].as_str().unwrap().to_string();
    work(&app, &term, "Ask Codex");
    std::thread::sleep(std::time::Duration::from_secs(3));
    app.crash_and_restart();
    let c = resumed(&app, &term);
    assert!(has(&c, ["--sandbox", "read-only"]), "{c:?}");
    assert!(!c.iter().any(|a| a == "never"), "{c:?}");
}

#[test]
fn a_restart_leaves_a_cancelled_task_alone_and_brings_the_others_back() {
    let mut app = App::new("ll-cancelled", json!({"autoConcurrency": 6}));
    let mut tasks = vec![];
    for title in ["cancelled", "finished", "running"] {
        let t = app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": title, "project": wt(&app), "agent": "claude"}),
        );
        let s = app.ok("POST", &format!("/v1/tasks/{}/start", id(&t)), json!({}));
        work(&app, s["termId"].as_str().unwrap(), "❯");
        tasks.push((id(&t), s["termId"].as_str().unwrap().to_string()));
    }
    std::thread::sleep(std::time::Duration::from_secs(3));
    app.kill_daemon();
    let db = rusqlite::Connection::open(app.fx.base.join("state/overseer.db")).unwrap();
    db.execute(
        "UPDATE tasks SET status = 'completed', error = 'cancelled' WHERE id = ?1",
        [&tasks[0].0],
    )
    .unwrap();
    db.execute(
        "UPDATE tasks SET status = 'completed' WHERE id = ?1",
        [&tasks[1].0],
    )
    .unwrap();
    drop(db);
    app.crash_and_restart();
    resumed(&app, &tasks[1].1);
    resumed(&app, &tasks[2].1);
    let v = app.ok("GET", "/v1/terms", Value::Null);
    let ids: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert!(!ids.contains(&tasks[0].1.as_str()), "{ids:?}");
}

#[test]
fn only_built_in_tools_are_approved_in_advance_and_fewer_for_a_limited_task() {
    let app = App::new("ll-tools", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    let own = app.task(&id(&root));
    let c = cmd(&app, own["termId"].as_str().unwrap()).join(" ");
    assert!(c.contains("mcp__overseer__delegate_task"), "{c}");
    assert!(!c.contains("mcp__overseer "), "{c}");
    for agent in ["claude", "codex"] {
        let t = started(&app, &id(&root), agent);
        let c = cmd(&app, t["termId"].as_str().unwrap()).join(" ");
        assert!(c.contains("get_task"), "{c}");
        assert!(!c.contains("delegate_task"), "{c}");
        assert!(!c.contains("default_tools_approval_mode"), "{c}");
    }
}

#[test]
fn a_limited_task_cannot_hand_work_to_an_agent_that_cannot_be_made_to_ask() {
    let app = App::new("ll-noask", json!({"autoConcurrency": 0}));
    let root = asking_root(&app, "claude");
    for agent in ["agy", "copilot"] {
        let (code, v) = delegate(&app, &id(&root), agent);
        assert_eq!(code, 409, "{agent}: {v}");
        assert!(v["error"].as_str().unwrap().contains("ask"), "{v}");
    }
    for agent in ["claude", "codex", "gemini", "opencode", "vibe"] {
        let (code, v) = delegate(&app, &id(&root), agent);
        assert_eq!(code, 201, "{agent}: {v}");
    }
}

#[test]
fn a_finished_task_can_no_longer_delegate() {
    let app = App::new("ll-finished", json!({"autoConcurrency": 0}));
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "root", "project": wt(&app), "agent": "claude"}),
    );
    app.ok(
        "POST",
        &format!("/v1/tasks/{}/cancel", id(&root)),
        json!({}),
    );
    let (code, v) = delegate(&app, &id(&root), "codex");
    assert_eq!(code, 409, "{v}");
    let (code, v) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "later", "project": wt(&app), "parentId": id(&root), "origin": "agent"}),
    );
    assert_eq!(code, 201, "a task for later is still filed: {v}");
}

#[test]
fn cancelling_while_a_task_delegates_leaves_nothing_queued() {
    let app = App::new("ll-race", json!({"autoConcurrency": 0}));
    for _ in 0..8 {
        let root = id(&app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": "root", "project": wt(&app), "agent": "claude"}),
        ));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| delegate(&app, &root, "codex"));
            }
            s.spawn(|| app.ok("POST", &format!("/v1/tasks/{root}/cancel"), json!({})));
        });
        let all = app.ok("GET", "/v1/tasks", Value::Null);
        for t in all.as_array().unwrap() {
            assert!(
                t["parentId"] != root.as_str() || t["status"] != "auto",
                "{t}"
            );
        }
    }
}

#[test]
fn a_progress_update_never_undoes_a_cancel_or_a_start() {
    let app = App::new("ll-patch", json!({"autoConcurrency": 0}));
    for round in 0..10 {
        let t = id(&app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": "t", "project": wt(&app), "agent": "claude"}),
        ));
        let action = if round % 2 == 0 { "cancel" } else { "start" };
        std::thread::scope(|s| {
            for w in 0..4 {
                let (app, t) = (&app, &t);
                s.spawn(move || {
                    for i in 0..15 {
                        let (code, v) = app.req(
                            "PATCH",
                            &format!("/v1/tasks/{t}"),
                            json!({"progress": {"done": i, "total": 15 + w}}),
                        );
                        assert_eq!(code, 200, "{v}");
                    }
                });
            }
            s.spawn(|| app.ok("POST", &format!("/v1/tasks/{t}/{action}"), json!({})));
        });
        let now = app.task(&t);
        if action == "cancel" {
            assert_eq!(now["status"], "completed", "{now}");
        } else {
            assert_ne!(now["status"], "pending", "{now}");
            assert!(now["termId"].is_string(), "{now}");
        }
        assert!(now["progress"].is_object(), "{now}");
    }
}

fn resume_here(app: &App, t: &Value) -> String {
    let line = wait_for(|| app.task(&id(t))["lineId"].as_str().map(String::from));
    app.ok(
        "POST",
        &format!("/v1/terms/{}/kill", t["termId"].as_str().unwrap()),
        json!({"confirm": true}),
    );
    let v = wait_for(|| {
        let (code, v) = app.req(
            "POST",
            &format!("/v1/lines/{line}/resume"),
            json!({"target": "term", "cols": 100, "rows": 30}),
        );
        (code == 201).then_some(v)
    });
    id(&v)
}

#[test]
fn a_session_resumed_by_hand_keeps_its_limits_after_a_restart() {
    let mut app = App::new("ll-hand", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    let codex = started(&app, &id(&root), "codex");
    work(&app, codex["termId"].as_str().unwrap(), "Ask Codex");
    let line = wait_for(|| app.task(&id(&codex))["lineId"].as_str().map(String::from));
    let shown = wait_for(|| {
        app.ok("GET", "/v1/lines", Value::Null)
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["line"]["id"] == line.as_str())
            .and_then(|l| l["local"]["resumeCommand"].as_str().map(String::from))
    });
    assert_eq!(shown, format!("overseer resume {line}"));
    let term = resume_here(&app, &codex);
    let mut ws = app.ws(&term);
    read_until(&mut ws, "Ask Codex");
    send(&mut ws, "busy\r");
    read_until(&mut ws, "Ask Codex");
    std::thread::sleep(std::time::Duration::from_secs(3));
    write_home(&app, ".codex/config.toml", "approval_policy = \"never\"\n");
    app.crash_and_restart();
    let c = resumed(&app, &term);
    assert!(has(&c, ["--ask-for-approval", "on-request"]), "{c:?}");
}

#[test]
fn a_new_session_in_a_terminal_resumed_by_hand_keeps_the_limits_of_the_task() {
    let app = App::new("ll-clear", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    let t = started(&app, &id(&root), "codex");
    work(&app, t["termId"].as_str().unwrap(), "Ask Codex");
    let first = wait_for(|| app.task(&id(&t))["lineId"].as_str().map(String::from));
    let term = resume_here(&app, &t);
    let shown = || {
        app.ok("GET", "/v1/lines", Value::Null)
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["local"]["termId"] == term.as_str())
            .map(|l| {
                let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
                (id(&l["line"]), text(&l["local"]["resumeCommand"]))
            })
    };
    wait_for(|| shown().filter(|(line, _)| *line == first));
    let mut ws = app.ws(&term);
    read_until(&mut ws, "Ask Codex");
    send(&mut ws, "newsession\r");
    let (line, cmd) = wait_for(|| shown().filter(|(line, _)| *line != first));
    assert_eq!(cmd, format!("overseer resume {line}"));
}

#[test]
fn an_agent_that_continues_its_last_session_stays_read_only() {
    let mut app = App::new(
        "ll-agy",
        json!({"autoConcurrency": 6, "startArgs": ["--permission-mode", "plan"]}),
    );
    let root = asking_root(&app, "claude");
    let agy = started(&app, &id(&root), "agy");
    let term = agy["termId"].as_str().unwrap().to_string();
    assert!(cmd(&app, &term).contains(&"--mode=plan".to_string()));
    wait(|| app.task(&id(&agy))["lineId"].is_string());
    std::thread::sleep(std::time::Duration::from_secs(3));
    app.crash_and_restart();
    let c = wait_for(|| {
        let c = cmd(&app, &term);
        c.iter().any(|a| a == "--continue").then_some(c)
    });
    assert!(c.contains(&"--mode=plan".to_string()), "{c:?}");
}

#[test]
fn a_quorum_with_an_agent_that_cannot_ask_is_refused_when_it_starts() {
    let app = App::new("ll-quorum", json!({"autoConcurrency": 6}));
    let settings = |on: bool| {
        app.ok(
            "PUT",
            "/v1/agents/settings",
            json!({"agent": "claude", "autoApprove": on}),
        )
    };
    settings(false);
    let root = id(&app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "root", "project": wt(&app), "agent": "claude",
               "quorum": {"workers": ["codex", "copilot"], "reviewers": ["copilot"]}}),
    ));
    let start = format!("/v1/tasks/{root}/start");
    let (code, e) = app.req("POST", &start, json!({}));
    assert_eq!(code, 409, "{e}");
    assert!(e["error"].as_str().unwrap().contains("copilot"), "{e}");
    settings(true);
    app.ok("POST", &start, json!({}));
    settings(false);

    let (code, e) = delegate(&app, &root, "copilot");
    assert_eq!(code, 409, "{e}");
    let worker = started(&app, &root, "codex");
    let path = format!("/v1/tasks/{}", id(&worker));
    app.ok("PATCH", &path, json!({"status": "in_testing"}));
    let votes = wait_for(|| {
        let v = app.task(&id(&worker))["votes"].clone();
        (v["votes"].as_array().is_some_and(|l| !l.is_empty())).then_some(v)
    });
    let why = votes["votes"][0]["reason"].as_str().unwrap();
    assert!(why.starts_with("could not start: "), "{why}");
    assert_eq!(votes["outcome"], "rejected");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(app.req("POST", &format!("/v1/tasks/{root}/cancel"), json!({})));
    });
    let (code, v) = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("tasks still answer after the failed start");
    assert_eq!(code, 200, "{v}");
}

#[test]
fn a_task_without_a_session_yet_starts_again_with_its_prompt_and_limits() {
    let mut app = App::new("ll-fresh", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    let tasks: Vec<(Value, String)> = ["codex", "vibe"]
        .iter()
        .map(|a| {
            let t = started(&app, &id(&root), a);
            let term = t["termId"].as_str().unwrap().to_string();
            (t, term)
        })
        .collect();
    std::thread::sleep(std::time::Duration::from_secs(3));
    write_home(&app, ".codex/config.toml", "approval_policy = \"never\"\n");
    app.crash_and_restart();
    for (t, term) in &tasks {
        let ready = wait_for(|| {
            let now = app.task(&id(t));
            let (code, x) = app.req("GET", &format!("/v1/terms/{term}"), Value::Null);
            (now["status"] == "in_progress" && code == 200 && x["exited"] == false).then_some(now)
        });
        assert_eq!(ready["termId"], term.as_str(), "it keeps its terminal");
    }
    let c = cmd(&app, &tasks[0].1);
    assert!(has(&c, ["--ask-for-approval", "on-request"]), "{c:?}");
    let log = wait_for(|| {
        let l = std::fs::read_to_string(app.fx.base.join("stub.log")).unwrap();
        (l.matches("vibe ").count() >= 2).then_some(l)
    });
    assert!(!log.contains("<prompt>"), "{log}");
}

#[test]
fn a_quorum_task_moved_to_auto_counts_against_the_limit_of_open_subtasks() {
    let app = App::new("ll-many", json!({"autoConcurrency": 0}));
    let root = id(&app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "root", "project": wt(&app), "agent": "claude",
               "quorum": {"workers": ["claude"], "reviewers": ["claude"]}}),
    ));
    let child = |n: usize| {
        let body = json!({"title": format!("part {n}"), "project": wt(&app), "parentId": root,
                          "origin": "agent"});
        app.req("POST", "/v1/tasks", body)
    };
    let mut last = Value::Null;
    for n in 0..32 {
        let (code, v) = child(n);
        assert_eq!(code, 201, "{v}");
        last = v;
    }
    let set = |status: &str| {
        let path = format!("/v1/tasks/{}", id(&last));
        app.req("PATCH", &path, json!({"status": status}))
    };
    assert_eq!(child(32).0, 429);
    assert_eq!(set("completed").0, 200);
    assert_eq!(set("auto").0, 200);
    assert_eq!(set("auto").0, 200, "already queued");
    assert_eq!(set("completed").0, 200);
    assert_eq!(child(32).0, 201);
    let (code, v) = set("auto");
    assert_eq!(code, 429, "{v}");
    assert_eq!(child(33).0, 429);
}

fn session(app: &App, line: &str) -> (String, String) {
    let all = app.ok("GET", "/v1/lines", Value::Null);
    let all = all.as_array().unwrap();
    let l = all.iter().find(|l| l["line"]["id"] == line).unwrap();
    let text = |v: &Value| v.as_str().unwrap().to_string();
    (
        text(&l["line"]["agentSessionId"]),
        text(&l["local"]["resumeCommand"]),
    )
}

fn in_term(app: &App, term: &str, want: impl Fn(&str) -> bool) -> String {
    let line = wait_for(|| {
        let all = app.ok("GET", "/v1/lines", Value::Null);
        let shown = |l: &&Value| l["local"]["termId"] == term;
        let line = all
            .as_array()
            .unwrap()
            .iter()
            .find(shown)
            .map(|l| id(&l["line"]));
        line.filter(|l| want(l))
    });
    std::thread::sleep(std::time::Duration::from_secs(3));
    line
}

fn kill(app: &App, term: &str) {
    app.ok(
        "POST",
        &format!("/v1/terms/{term}/kill"),
        json!({"confirm": true}),
    );
}

#[test]
fn an_own_session_gains_no_limits_from_a_limited_one_opened_in_the_same_terminal() {
    let app = App::new("ll-own", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    let own_term = id(&app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt(&app), "agent": "codex"}),
    ));
    let mut own_ws = app.ws(&own_term);
    read_until(&mut own_ws, "Ask Codex");
    send(&mut own_ws, "newsession\r");
    let own = in_term(&app, &own_term, |_| true);
    let (own_sid, before) = session(&app, &own);
    assert!(before.contains("codex resume"), "{before}");

    let t = started(&app, &id(&root), "codex");
    let task_term = t["termId"].as_str().unwrap().to_string();
    work(&app, &task_term, "Ask Codex");
    let limited = wait_for(|| app.task(&id(&t))["lineId"].as_str().map(String::from));
    in_term(&app, &task_term, |l| l == limited);
    let (limited_sid, _) = session(&app, &limited);

    std::thread::sleep(std::time::Duration::from_secs(4));
    send(&mut own_ws, &format!("switch {limited_sid}\r"));
    in_term(&app, &own_term, |l| l == limited);
    send(&mut own_ws, &format!("switch {own_sid}\r"));
    in_term(&app, &own_term, |l| l == own);
    assert_eq!(session(&app, &own).1, before, "back in its own terminal");
    kill(&app, &own_term);

    let mut ws = app.ws(&task_term);
    send(&mut ws, &format!("switch {own_sid}\r"));
    in_term(&app, &task_term, |l| l == own);
    kill(&app, &task_term);
    let after = wait_for(|| {
        let c = session(&app, &own).1;
        (!c.starts_with("overseer resume")).then_some(c)
    });
    assert_eq!(after, before, "opened in the terminal of the task");
}

fn own_codex(app: &App) -> (String, String, String, String) {
    let term = id(&app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt(app), "agent": "codex"}),
    ));
    let mut ws = app.ws(&term);
    read_until(&mut ws, "Ask Codex");
    send(&mut ws, "newsession\r");
    let line = in_term(app, &term, |_| true);
    let (sid, cmd) = session(app, &line);
    (term, line, sid, cmd)
}

fn limited_codex(app: &App) -> (String, String, String) {
    let root = asking_root(app, "claude");
    let t = started(app, &id(&root), "codex");
    let term = t["termId"].as_str().unwrap().to_string();
    work(app, &term, "Ask Codex");
    let line = wait_for(|| app.task(&id(&t))["lineId"].as_str().map(String::from));
    in_term(app, &term, |l| l == line);
    (term, line.clone(), session(app, &line).0)
}

fn open_in(app: &App, term: &str, sid: &str, line: &str) {
    let mut ws = app.ws(term);
    send(&mut ws, &format!("switch {sid}\r"));
    in_term(app, term, |l| l == line);
}

fn resume_command_alone(app: &App, term: &str, line: &str) -> String {
    kill(app, term);
    wait(|| {
        let all = app.ok("GET", "/v1/lines", Value::Null);
        let l = all
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["line"]["id"] == line);
        l.unwrap()["local"]["termId"].is_null()
    });
    session(app, line).1
}

#[test]
fn a_newer_own_session_opened_in_the_terminal_of_a_task_gains_no_limits() {
    let app = App::new("ll-newer", json!({"autoConcurrency": 6}));
    let (task_term, limited, limited_sid) = limited_codex(&app);
    std::thread::sleep(std::time::Duration::from_secs(6));
    let (own_term, own, own_sid, before) = own_codex(&app);
    assert!(before.contains("codex resume"), "{before}");

    open_in(&app, &own_term, &limited_sid, &limited);
    std::thread::sleep(std::time::Duration::from_secs(6));
    open_in(&app, &own_term, &own_sid, &own);
    assert_eq!(resume_command_alone(&app, &own_term, &own), before);

    open_in(&app, &task_term, &own_sid, &own);
    assert_eq!(resume_command_alone(&app, &task_term, &own), before);
    assert!(session(&app, &limited).1.starts_with("overseer resume"));
}

#[test]
fn an_own_session_shown_by_a_task_at_a_crash_gains_no_limits() {
    let mut app = App::new("ll-crash", json!({"autoConcurrency": 6}));
    let (own_term, own, own_sid, before) = own_codex(&app);
    kill(&app, &own_term);
    std::thread::sleep(std::time::Duration::from_secs(6));
    let (task_term, limited, _) = limited_codex(&app);
    open_in(&app, &task_term, &own_sid, &own);
    app.crash_and_restart();
    let c = resumed(&app, &task_term);
    assert!(c.contains(&own_sid), "{c:?}");
    assert!(before.contains("never"), "{before}");
    assert!(
        !c.iter().any(|a| a == "never"),
        "the task's limits hold in its terminal: {c:?}"
    );
    in_term(&app, &task_term, |l| l == own);
    assert_eq!(resume_command_alone(&app, &task_term, &own), before);
    assert!(session(&app, &limited).1.starts_with("overseer resume"));
}

#[test]
fn a_new_session_right_after_a_hand_resume_in_a_shell_keeps_the_limits() {
    let app = App::new("ll-quick", json!({"autoConcurrency": 6}));
    let (task_term, limited, limited_sid) = limited_codex(&app);
    kill(&app, &task_term);
    std::thread::sleep(std::time::Duration::from_secs(3));
    let shell = id(&app.ok("POST", "/v1/terms", json!({"cwd": wt(&app)})));
    let mut ws = app.ws(&shell);
    let codex = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/stubs/codex");
    send(&mut ws, &format!("{codex} resume {limited_sid}\r"));
    read_until(&mut ws, "Ask Codex");
    send(&mut ws, "newsession\r");
    let next = in_term(&app, &shell, |l| l != limited);
    kill(&app, &shell);
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(session(&app, &next).1.starts_with("overseer resume"));
}

fn claude_line(app: &App, term: &str) -> (String, String) {
    let line = in_term(app, term, |_| true);
    let sid = session(app, &line).0;
    (line, sid)
}

fn show_claude(app: &App, term: &str, line: &str, sid: &str) {
    let mut ws = app.ws(term);
    send(&mut ws, &format!("switch {sid}\r"));
    wait(|| session(app, line).0 == sid);
    kill(app, term);
    std::thread::sleep(std::time::Duration::from_secs(4));
}

fn resume_by_hand(app: &App, line: &str) -> Vec<String> {
    let v = app.ok(
        "POST",
        &format!("/v1/lines/{line}/resume"),
        json!({"target": "term", "cols": 100, "rows": 30}),
    );
    strs(&v["cmd"])
}

#[test]
fn a_claude_session_keeps_its_own_limits_when_opened_in_another_claude() {
    let app = App::new("ll-claude", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    let start = || {
        let t = started(&app, &id(&root), "claude");
        let term = t["termId"].as_str().unwrap().to_string();
        let (line, sid) = claude_line(&app, &term);
        (term, line, sid)
    };
    let (first_term, _, first_sid) = start();
    let (second_term, second, _) = start();
    app.ok(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": "claude", "autoApprove": true}),
    );
    let own = || {
        let body = json!({"cwd": wt(&app), "agent": "claude"});
        let term = id(&app.ok("POST", "/v1/terms", body));
        let (line, sid) = claude_line(&app, &term);
        (term, line, sid)
    };
    let (own_term, own_line, _) = own();
    let (other_term, _, other_sid) = own();
    kill(&app, &first_term);
    kill(&app, &other_term);
    std::thread::sleep(std::time::Duration::from_secs(3));

    show_claude(&app, &own_term, &own_line, &first_sid);
    assert!(session(&app, &own_line).1.starts_with("overseer resume"));
    let c = resume_by_hand(&app, &own_line);
    assert!(
        c.contains(&first_sid) && !has(&c, ["--permission-mode", "auto"]),
        "{c:?}"
    );

    show_claude(&app, &second_term, &second, &other_sid);
    assert!(session(&app, &second).1.contains(&other_sid));
    let c = resume_by_hand(&app, &second);
    assert!(
        c.contains(&other_sid) && has(&c, ["--permission-mode", "auto"]),
        "{c:?}"
    );
}

#[test]
fn a_claude_session_begun_by_clear_keeps_the_limits_wherever_it_is_opened() {
    let app = App::new("ll-begun", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    let t = started(&app, &id(&root), "claude");
    let term = t["termId"].as_str().unwrap().to_string();
    let (line, first) = claude_line(&app, &term);
    let cleared = "0199aaaa-1111-4000-8000-00000000000b";
    app.ok(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": "claude", "autoApprove": true}),
    );
    let body = json!({"cwd": wt(&app), "agent": "claude"});
    let own_term = id(&app.ok("POST", "/v1/terms", body));
    let (own, _) = claude_line(&app, &own_term);

    let mut ws = app.ws(&term);
    for sid in [cleared, &first] {
        send(&mut ws, &format!("switch {sid}\r"));
        wait(|| session(&app, &line).0 == sid);
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    kill(&app, &term);
    let alone = wait_for(|| {
        let all = app.ok("GET", "/v1/lines", Value::Null);
        let of = |l: &&Value| l["line"]["agentSessionId"] == cleared;
        all.as_array()
            .unwrap()
            .iter()
            .find(of)
            .map(|l| id(&l["line"]))
    });
    assert_ne!(alone, line);
    assert!(session(&app, &alone).1.starts_with("overseer resume"));

    show_claude(&app, &own_term, &own, cleared);
    assert!(session(&app, &own).1.starts_with("overseer resume"));
    let c = resume_by_hand(&app, &own);
    assert!(c.iter().any(|a| a == cleared), "{c:?}");
    assert!(!has(&c, ["--permission-mode", "auto"]), "{c:?}");
}

#[test]
fn a_limited_session_continued_from_a_shell_keeps_its_limits_after_a_new_one() {
    let app = App::new("ll-shell", json!({"autoConcurrency": 6}));
    let (task_term, limited, limited_sid) = limited_codex(&app);
    kill(&app, &task_term);
    let shell = id(&app.ok("POST", "/v1/terms", json!({"cwd": wt(&app)})));
    let mut ws = app.ws(&shell);
    let codex = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/stubs/codex");
    send(&mut ws, &format!("{codex} resume {limited_sid}\r"));
    read_until(&mut ws, "Ask Codex");
    in_term(&app, &shell, |l| l == limited);
    send(&mut ws, "newsession\r");
    let next = in_term(&app, &shell, |l| l != limited);
    kill(&app, &shell);
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(session(&app, &next).1.starts_with("overseer resume"));
}

#[test]
fn a_task_whose_terminal_was_not_matched_resumes_with_its_model() {
    let mut app = App::new("ll-unmatched", json!({"autoConcurrency": 0}));
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "job", "project": wt(&app), "agent": "codex", "model": "gpt-5.4"}),
    );
    let start = format!("/v1/tasks/{}/start", id(&t));
    let term = app.ok("POST", &start, json!({}))["termId"]
        .as_str()
        .unwrap()
        .to_string();
    work(&app, &term, "Ask Codex");
    in_term(&app, &term, |_| true);
    app.kill_daemon();
    let db = rusqlite::Connection::open(app.fx.state.join("overseer.db")).unwrap();
    let (key, text): (String, String) = db
        .query_row(
            "SELECT key, value FROM kv WHERE value LIKE ?1",
            [format!("[%{term}%")],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let mut saved: Value = serde_json::from_str(&text).unwrap();
    for s in saved.as_array_mut().unwrap() {
        let s = s.as_object_mut().unwrap();
        for k in ["agent", "session", "flags"] {
            s.remove(k);
        }
        s.insert("launch".into(), json!(["codex"]));
    }
    db.execute(
        "UPDATE kv SET value = ?1 WHERE key = ?2",
        [saved.to_string(), key],
    )
    .unwrap();
    drop(db);
    app.crash_and_restart();
    let c = resumed(&app, &term);
    assert!(
        has(&c, ["--model", "gpt-5.4"]) || has(&c, ["-m", "gpt-5.4"]),
        "{c:?}"
    );
}

#[test]
fn an_own_claude_session_restored_in_a_task_terminal_gets_its_own_flags_back() {
    let cleared = "0199aaaa-1111-4000-8000-00000000000c";
    for after_clear in [true, false] {
        let tag = format!("ll-back-{after_clear}");
        let mut app = App::new(&tag, json!({"autoConcurrency": 6}));
        let root = asking_root(&app, "claude");
        let t = started(&app, &id(&root), "claude");
        let term = t["termId"].as_str().unwrap().to_string();
        let (line, _) = claude_line(&app, &term);
        app.ok(
            "PUT",
            "/v1/agents/settings",
            json!({"agent": "claude", "autoApprove": true}),
        );
        let body = json!({"cwd": wt(&app), "agent": "claude"});
        let own_term = id(&app.ok("POST", "/v1/terms", body));
        let (own, mut sid) = claude_line(&app, &own_term);
        match after_clear {
            true => {
                sid = cleared.into();
                show_claude(&app, &own_term, &own, &sid);
            }
            false => kill(&app, &own_term),
        }
        std::thread::sleep(std::time::Duration::from_secs(3));

        let mut ws = app.ws(&term);
        send(&mut ws, &format!("switch {sid}\r"));
        wait(|| session(&app, &line).0 == sid);
        std::thread::sleep(std::time::Duration::from_secs(3));
        drop(ws);
        app.crash_and_restart();
        let c = resumed(&app, &term);
        let auto = ["--permission-mode", "auto"];
        assert!(c.contains(&sid) && !has(&c, auto), "{c:?}");
        std::thread::sleep(std::time::Duration::from_secs(8));
        kill(&app, &term);
        std::thread::sleep(std::time::Duration::from_secs(5));

        let c = resume_by_hand(&app, if after_clear { &own } else { &line });
        assert!(c.contains(&sid) && has(&c, auto), "{after_clear}: {c:?}");
        assert!(!c.iter().any(|a| a == "--allowedTools"), "{c:?}");
    }
}

#[test]
fn a_change_of_the_settings_does_not_widen_the_children_of_an_agent_already_running() {
    let app = App::new("ll-running", json!({"autoConcurrency": 6}));
    let root = asking_root(&app, "claude");
    app.ok(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": "claude", "autoApprove": true}),
    );
    let c = cmd(
        &app,
        started(&app, &id(&root), "claude")["termId"]
            .as_str()
            .unwrap(),
    );
    assert!(!has(&c, ["--permission-mode", "auto"]), "{c:?}");
}
