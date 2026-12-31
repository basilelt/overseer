#![cfg(unix)]
mod common;

use common::{read_until, send, version, wait, wait_for, App};
use serde_json::{json, Value};

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

fn started(app: &App, title: &str) -> Value {
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": title, "project": wt, "agent": "claude"}),
    );
    let t = app.ok(
        "POST",
        &format!("/v1/tasks/{}/start", text(&t["id"])),
        json!({}),
    );
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    read_until(&mut ws, &format!("got: {title}"));
    wait(|| line(app, t["lineId"].as_str().unwrap())["local"]["pid"].is_number());
    t
}

fn line(app: &App, id: &str) -> Value {
    app.ok("GET", "/v1/lines", Value::Null)
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["line"]["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

fn screen(app: &App, line: &str) -> String {
    app.ok("GET", &format!("/v1/lines/{line}/screen"), Value::Null)["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn asks(app: &App, t: &Value) {
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    send(&mut ws, "multiask\r");
    read_until(&mut ws, "Enter to select");
    wait(|| line(app, t["lineId"].as_str().unwrap())["local"]["needsInput"] == true);
}

fn answers(app: &App, t: &Value) {
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    send(&mut ws, "approved\r");
    wait(|| line(app, t["lineId"].as_str().unwrap())["local"]["needsInput"] != true);
}

#[test]
fn a_message_waits_until_the_agent_has_its_answer_then_arrives_once() {
    let app = App::new("ready-message", json!({"autoConcurrency": 0}));
    let t = started(&app, "worker");
    let (id, l) = (text(&t["id"]), text(&t["lineId"]));
    asks(&app, &t);
    let m = app.ok(
        "POST",
        &format!("/v1/tasks/{id}/messages"),
        json!({"body": "hello there", "from": null}),
    );
    assert_eq!(m["delivered"], false, "{m}");
    assert!(m["held"].as_str().unwrap().contains("answer"), "{m}");
    let kept = app.ok("GET", &format!("/v1/tasks/{id}/messages"), Value::Null);
    assert!(
        kept[0]["held"].as_str().unwrap().contains("answer"),
        "{kept}"
    );
    assert!(!screen(&app, &l).contains("hello there"));

    answers(&app, &t);
    wait(|| {
        app.ok("GET", &format!("/v1/tasks/{id}/messages"), Value::Null)[0]["delivered"] == true
    });
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    read_until(
        &mut ws,
        "got: [Overseer] Message from the user: hello there",
    );
    let m = app.ok(
        "POST",
        &format!("/v1/tasks/{id}/messages"),
        json!({"body": "second one", "from": null}),
    );
    assert_eq!(m["delivered"], true, "{m}");
    let out = read_until(&mut ws, "got: [Overseer] Message from the user: second one");
    assert_eq!(out.matches("got: [Overseer]").count(), 1, "{out}");
}

#[test]
fn review_feedback_is_refused_with_a_reason_while_the_agent_asks() {
    let app = App::new("ready-review", json!({"autoConcurrency": 0}));
    let t = started(&app, "worker");
    let id = text(&t["id"]);
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{id}"),
        json!({"status": "in_testing"}),
    );
    asks(&app, &t);
    for body in [
        json!({"action": "reject", "message": "rename it"}),
        json!({"action": "approve", "merge": true}),
    ] {
        let (code, v) = app.req("POST", &format!("/v1/tasks/{id}/review"), body);
        assert_eq!(code, 409, "{v}");
        assert!(v["error"].as_str().unwrap().contains("answer"), "{v}");
        assert_eq!(app.task(&id)["status"], "in_testing");
    }
    assert!(!screen(&app, t["lineId"].as_str().unwrap()).contains("rename it"));
    answers(&app, &t);
    app.ok(
        "POST",
        &format!("/v1/tasks/{id}/review"),
        json!({"action": "reject", "message": "rename it"}),
    );
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    read_until(&mut ws, "got: rename it");
    assert_eq!(app.task(&id)["status"], "in_progress");
}

#[test]
fn a_broadcast_skips_or_queues_an_agent_that_shows_a_menu() {
    let app = App::new("ready-broadcast", json!({"autoConcurrency": 0}));
    let t = started(&app, "worker");
    let l = text(&t["lineId"]);
    asks(&app, &t);
    let post = |b: Value| app.ok("POST", "/v1/broadcast", b)["results"][0].clone();
    let r = post(json!({"text": "rebase now", "lineIds": [l], "onlyIdle": false}));
    assert_eq!(r["result"], "skipped", "{r}");
    assert!(r["reason"].as_str().unwrap().contains("answer"), "{r}");
    let r = post(json!({"text": "rebase now", "lineIds": [l], "queue": true}));
    assert_eq!(r["result"], "queued", "{r}");
    assert!(!screen(&app, &l).contains("rebase now"));
    answers(&app, &t);
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    read_until(&mut ws, "got: rebase now");
}

#[test]
fn text_typed_by_the_user_is_never_sent_along_with_a_message() {
    let app = App::new("ready-typed", json!({"autoConcurrency": 0}));
    let t = started(&app, "worker");
    let id = text(&t["id"]);
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    send(&mut ws, "half a thought");
    wait(|| screen(&app, t["lineId"].as_str().unwrap()).contains("half a thought"));
    let m = app.ok(
        "POST",
        &format!("/v1/tasks/{id}/messages"),
        json!({"body": "hello", "from": null}),
    );
    assert_eq!(m["delivered"], false, "{m}");
    assert!(m["held"].as_str().unwrap().contains("input box"), "{m}");
    send(&mut ws, "\r");
    read_until(&mut ws, "got: half a thought\r\n");
    read_until(&mut ws, "got: [Overseer] Message from the user: hello");
}

#[test]
fn messages_sent_one_right_after_the_other_all_arrive() {
    let app = App::new("ready-burst", json!({"autoConcurrency": 0}));
    let t = started(&app, "worker");
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    for i in 0..5 {
        let m = app.ok(
            "POST",
            &format!("/v1/tasks/{}/messages", text(&t["id"])),
            json!({"body": format!("part {i}"), "from": null}),
        );
        assert_eq!(m["delivered"], true, "{m}");
    }
    let out = read_until(&mut ws, "got: [Overseer] Message from the user: part 4");
    for i in 0..5 {
        let line = format!("got: [Overseer] Message from the user: part {i}");
        assert_eq!(out.matches(&line).count(), 1, "{out}");
    }
}

fn agent_message(app: &App, from: &Value, to: &Value) -> (u16, Value) {
    app.req(
        "POST",
        &format!("/v1/lines/{}/agent-message", text(&to["lineId"])),
        json!({"from": from["id"], "body": "ping"}),
    )
}

#[test]
fn an_agent_message_to_a_session_that_asks_is_refused_until_it_is_ready() {
    let app = App::new("ready-agent", json!({"autoConcurrency": 0}));
    let (a, b) = (started(&app, "sender"), started(&app, "receiver"));
    asks(&app, &b);
    let (code, v) = agent_message(&app, &a, &b);
    assert_eq!(code, 409, "{v}");
    answers(&app, &b);
    let (code, v) = agent_message(&app, &a, &b);
    assert_eq!(code, 200, "{v}");
}

#[test]
fn an_agent_that_must_ask_cannot_message_a_session_that_does_not() {
    let app = App::new("ready-cap", json!({"autoConcurrency": 0}));
    let auto = |on: bool| {
        app.ok(
            "PUT",
            "/v1/agents/settings",
            json!({"agent": "claude", "autoApprove": on}),
        )
    };
    auto(true);
    let loose = started(&app, "loose");
    auto(false);
    let (strict, peer) = (started(&app, "strict"), started(&app, "peer"));
    let (code, v) = agent_message(&app, &strict, &loose);
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("approvals"), "{v}");
    let (code, v) = agent_message(&app, &strict, &peer);
    assert_eq!(code, 200, "{v}");
    let to_task = |to: &Value| {
        app.req(
            "POST",
            &format!("/v1/tasks/{}/messages", text(&to["id"])),
            json!({"from": strict["id"], "body": "ping"}),
        )
    };
    let (code, v) = to_task(&loose);
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("approvals"), "{v}");
    let (code, v) = to_task(&peer);
    assert_eq!((code, &v["delivered"]), (201, &json!(true)), "{v}");
}

#[test]
fn agents_that_delegate_and_their_delegates_can_always_message_each_other() {
    let app = App::new("ready-kin", json!({"autoConcurrency": 4}));
    app.ok(
        "PUT",
        "/v1/agents/settings",
        json!({"agent": "claude", "autoApprove": false}),
    );
    let root = started(&app, "root");
    let kids: Vec<Value> = ["one", "two"]
        .iter()
        .map(|title| {
            let d = app.ok(
                "POST",
                "/v1/tasks",
                json!({"title": title, "project": root["project"], "parentId": root["id"],
                    "origin": "agent", "agent": "claude", "status": "auto"}),
            );
            let id = text(&d["id"]);
            wait(|| app.task(&id)["termId"].is_string());
            app.task(&id)
        })
        .collect();
    for (from, to) in [(&root, &kids[0]), (&kids[0], &root), (&kids[0], &kids[1])] {
        let (code, v) = app.req(
            "POST",
            &format!("/v1/tasks/{}/messages", text(&to["id"])),
            json!({"from": from["id"], "body": "ping"}),
        );
        assert_eq!(code, 201, "{v}");
    }
}

#[test]
fn a_question_that_is_no_longer_on_screen_does_not_hold_messages() {
    let app = App::new("ready-stale", json!({"autoConcurrency": 0}));
    let t = started(&app, "worker");
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    send(&mut ws, "ask\r");
    wait(|| line(&app, t["lineId"].as_str().unwrap())["local"]["needsInput"] == true);
    let m = app.ok(
        "POST",
        &format!("/v1/tasks/{}/messages", text(&t["id"])),
        json!({"body": "hello", "from": null}),
    );
    assert_eq!(m["delivered"], true, "{m}");
    read_until(&mut ws, "got: [Overseer] Message from the user: hello");
}

#[test]
fn a_shell_whose_agent_has_exited_gets_no_agent_messages() {
    let app = App::new("ready-shell", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let shell = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/sh"], "cols": 100, "rows": 30}),
    );
    let term = text(&shell["id"]);
    let mut ws = app.ws(&term);
    send(
        &mut ws,
        "claude --session-id dddddddd-0000-4000-8000-000000000999\r",
    );
    read_until(&mut ws, "❯");
    let bound = |app: &App| {
        app.ok("GET", &format!("/v1/terms/{term}"), Value::Null)["lineId"]
            .as_str()
            .map(str::to_string)
    };
    let l = wait_for(|| bound(&app));
    let sender = started(&app, "sender");
    let r = app.ok(
        "POST",
        "/v1/broadcast",
        json!({"text": "to the agent", "lineIds": [l], "onlyIdle": false}),
    );
    assert_eq!(r["results"][0]["result"], "sent", "{r}");
    read_until(&mut ws, "got: to the agent");

    send(&mut ws, "\u{4}");
    wait(|| line(&app, &l)["local"]["pid"].is_null());
    wait(|| bound(&app).is_none());
    let r = app.ok(
        "POST",
        "/v1/broadcast",
        json!({"text": "echo leaked", "lineIds": [l], "onlyIdle": false}),
    );
    assert_eq!(r["results"][0]["result"], "refused", "{r}");
    let (code, v) = app.req(
        "POST",
        &format!("/v1/lines/{l}/agent-message"),
        json!({"from": sender["id"], "body": "echo leaked"}),
    );
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("resume"), "{v}");
    send(&mut ws, "echo end-$((1+1))\r");
    let out = read_until(&mut ws, "end-2");
    assert!(!out.contains("leaked"), "{out}");
}

fn upgrade(app: &App, epoch: u64) {
    let (code, r) = app.req(
        "POST",
        "/v1/upgrade",
        json!({"path": common::bin(), "force": true}),
    );
    assert_eq!(code, 202, "{r}");
    wait(|| version(&app.fx.sock).is_some_and(|v| v["epoch"] == epoch));
}

fn times(app: &App, line: &str, text: &str) -> usize {
    screen(app, line).matches(&format!("got: {text}")).count()
}

#[test]
fn a_first_prompt_behind_the_trust_dialog_survives_an_upgrade_and_a_crash() {
    for how in ["upgrade", "crash"] {
        let mut app = App::new(&format!("ready-first-{how}"), json!({"autoConcurrency": 0}));
        std::fs::write(app.fx.base.join("stub.log.trust"), "").unwrap();
        let wt = app.fx.wt.to_string_lossy().into_owned();
        let t = app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": "worker", "project": wt, "agent": "claude"}),
        );
        let path = format!("/v1/tasks/{}", text(&t["id"]));
        app.ok(
            "POST",
            &format!("{path}/messages"),
            json!({"body": "early message"}),
        );
        let t = app.ok("POST", &format!("{path}/start"), json!({}));
        let term = text(&t["termId"]);
        let mut ws = app.ws(&term);
        read_until(&mut ws, "Quick safety");
        let delivered = |app: &App| {
            app.ok("GET", &format!("{path}/messages"), Value::Null)[0]["delivered"].clone()
        };
        std::thread::sleep(std::time::Duration::from_millis(2500));
        assert_eq!(delivered(&app), false, "the agent does not have it yet");
        drop(ws);
        match how {
            "upgrade" => upgrade(&app, 1),
            _ => app.crash_and_restart(),
        }
        let mut ws = app.ws(&term);
        read_until(&mut ws, "Quick safety");
        send(&mut ws, "trust\r");
        read_until(&mut ws, "got: worker");
        wait(|| delivered(&app) == true);
        assert!(!app.fx.state.join("prompts.json").exists());
        std::thread::sleep(std::time::Duration::from_secs(3));
        let shown = screen(&app, &text(&app.task(&text(&t["id"]))["lineId"]));
        assert_eq!(shown.matches("got: worker").count(), 1, "{how}: {shown}");
        let got = shown.lines().filter(|l| l.starts_with("got: "));
        let early = got.filter(|l| l.contains("early message")).count();
        assert_eq!(early, 1, "{how}: {shown}");
    }
}

#[test]
fn a_message_sent_while_the_daemon_replaces_itself_arrives_once() {
    let app = App::with_env(
        "ready-upgrade",
        json!({"autoConcurrency": 0}),
        &[("SB_STUB_PASTE", "1")],
    );
    let t = started(&app, "worker");
    let (id, line) = (text(&t["id"]), text(&t["lineId"]));
    for (n, after) in [(1u64, 50), (2, 200), (3, 330)] {
        let body = format!("upgrade{n}x");
        std::thread::scope(|s| {
            let (app, id, body) = (&app, &id, &body);
            s.spawn(move || {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    app.req(
                        "POST",
                        &format!("/v1/tasks/{id}/messages"),
                        json!({"body": body}),
                    )
                }));
            });
            std::thread::sleep(std::time::Duration::from_millis(after));
            upgrade(app, n);
        });
        let all = || app.ok("GET", &format!("/v1/tasks/{id}/messages"), Value::Null);
        wait(|| {
            all()
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["body"] == body.as_str() && m["delivered"] == true)
        });
        std::thread::sleep(std::time::Duration::from_secs(2));
        let said = format!("[Overseer] Message from the user: {body}");
        assert_eq!(times(&app, &line, &said), 1, "{}", screen(&app, &line));
    }
}

#[test]
fn a_queued_broadcast_survives_an_upgrade_that_starts_while_it_is_typed() {
    let app = App::with_env(
        "ready-queue-upgrade",
        json!({"autoConcurrency": 0}),
        &[("SB_STUB_PASTE", "1")],
    );
    let t = started(&app, "worker");
    let l = text(&t["lineId"]);
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    send(&mut ws, "busy\r");
    wait(|| line(&app, &l)["local"]["busy"] == true);
    let r = app.ok(
        "POST",
        "/v1/broadcast",
        json!({"text": "queued words", "lineIds": [l], "queue": true}),
    );
    assert_eq!(r["results"][0]["result"], "queued");
    send(&mut ws, "done\r");
    read_until(&mut ws, "queued words");
    drop(ws);
    upgrade(&app, 1);
    wait(|| times(&app, &l, "queued words") == 1);
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(times(&app, &l, "queued words"), 1);
}

#[test]
fn a_suspended_agent_gets_nothing_and_neither_does_its_shell() {
    let app = App::new("ready-suspended", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let shell = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/bash", "--norc", "-i"], "cols": 100, "rows": 30}),
    );
    let term = text(&shell["id"]);
    let mut ws = app.ws(&term);
    send(&mut ws, "PS1='❯ '\r");
    send(
        &mut ws,
        "claude --session-id dddddddd-0000-4000-8000-000000000999\r",
    );
    let l = wait_for(|| {
        app.ok("GET", &format!("/v1/terms/{term}"), Value::Null)["lineId"]
            .as_str()
            .map(str::to_string)
    });
    wait(|| line(&app, &l)["local"]["pid"].is_number());
    let hey = |words: &str| {
        app.ok(
            "POST",
            "/v1/broadcast",
            json!({"text": words, "lineIds": [l], "onlyIdle": false}),
        )["results"][0]
            .clone()
    };
    wait(|| hey("before")["result"] == "sent");
    send(&mut ws, "\u{1a}");
    read_until(&mut ws, "Stopped");
    let r = hey("echo leaked-$((40+2))");
    assert_eq!(r["result"], "skipped", "{r}");
    assert!(r["reason"].as_str().unwrap().contains("Ctrl+Z"), "{r}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!screen(&app, &l).contains("leaked-"));
}
