mod common;

use common::{bin, mcp, read_until, send, wait_for, App};
use serde_json::{json, Value};

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn repo(app: &App) -> String {
    app.fx.wt.to_string_lossy().into_owned()
}

fn root(app: &App) -> String {
    id(&app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "root", "project": repo(app), "agent": "claude"}),
    ))
}

fn child(app: &App, parent: &str, title: &str, agent: &str) -> String {
    let (code, v) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": title, "project": repo(app), "parentId": parent, "origin": "agent",
               "agent": agent, "status": "auto"}),
    );
    assert_eq!(code, 201, "{v}");
    id(&v)
}

fn call(app: &App, own: &str, tool: &str, args: Value) -> Value {
    let out = mcp(
        app,
        Some(own),
        &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                 "params": {"name": tool, "arguments": args}})],
    );
    out[0]["result"].clone()
}

fn awaited(app: &App, own: &str, task: &str) -> Value {
    call(
        app,
        own,
        "await_task",
        json!({"id": task, "timeoutSeconds": 0}),
    )["structuredContent"]
        .clone()
}

fn started(app: &App, task: &str) -> Value {
    wait_for(|| {
        Some(app.task(task)).filter(|t| t["status"] == "in_progress" && t["lineId"].is_string())
    })
}

fn line(app: &App, task: &str) -> Option<Value> {
    let id = app.task(task)["lineId"].clone();
    app.ok("GET", "/v1/lines?all=true", Value::Null)
        .as_array()?
        .iter()
        .find(|l| l["line"]["id"] == id)
        .cloned()
}

fn turn(app: &App, t: &Value) {
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    read_until(&mut ws, "❯");
    send(&mut ws, "busy\r");
    wait_for(|| line(app, &id(t)).filter(|l| l["local"]["busy"] == true));
    send(&mut ws, "done\r");
    wait_for(|| (app.task(&id(t))["status"] == "in_testing").then_some(()));
}

fn say(app: &App, t: &Value, text: &str) {
    let sid = wait_for(|| line(app, &id(t)))["line"]["agentSessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let file = walk(&app.fx.base.join("home/.claude/projects"), &sid);
    let entry = json!({"type": "assistant", "sessionId": sid, "timestamp": "2026-01-01T00:00:00Z",
        "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}});
    let mut f = std::fs::OpenOptions::new().append(true).open(file).unwrap();
    std::io::Write::write_all(&mut f, format!("{entry}\n").as_bytes()).unwrap();
}

fn walk(dir: &std::path::Path, sid: &str) -> std::path::PathBuf {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|p| p.path().join(format!("{sid}.jsonl")))
        .find(|p| p.is_file())
        .unwrap()
}

#[test]
fn a_parent_gets_the_whole_answer_or_is_told_that_it_is_cut() {
    let app = App::new("dr-answer", json!({"autoConcurrency": 2}));
    let boss = root(&app);
    let kid = child(&app, &boss, "part", "claude");
    let t = started(&app, &kid);
    turn(&app, &t);
    say(&app, &t, &format!("{}END", "é".repeat(3000)));
    let v = awaited(&app, &boss, &kid);
    let got = v["lastMessage"].as_str().unwrap();
    assert_eq!((got.chars().count(), got.ends_with("END")), (3003, true));
    assert_eq!((&v["truncated"], &v["note"]), (&Value::Null, &Value::Null));
    say(&app, &t, &"x".repeat(70 << 10));
    let v = awaited(&app, &boss, &kid);
    assert_eq!(v["lastMessage"].as_str().unwrap().len(), 64 << 10);
    assert_eq!(v["truncated"], true);
    assert!(v["note"].as_str().unwrap().contains("send_message"));
    let l = wait_for(|| line(&app, &kid));
    let line = l["line"]["id"].as_str().unwrap();
    let short = app.ok("GET", &format!("/v1/lines/{line}/activity"), Value::Null);
    assert_eq!(short["lastAssistantText"].as_str().unwrap().len(), 500);
    assert_eq!(short["lastReply"], Value::Null);
}

#[test]
fn an_agent_that_got_its_prompt_as_an_argument_and_reports_nothing_still_finishes() {
    let app = App::new("dr-agy", json!({"autoConcurrency": 2}));
    let boss = root(&app);
    let kid = child(&app, &boss, "answer slowly", "agy");
    started(&app, &kid);
    wait_for(|| (app.task(&kid)["status"] == "in_testing").then_some(()));
    let v = awaited(&app, &boss, &kid);
    assert_eq!(
        (&v["done"], &v["lastMessage"]),
        (&json!(true), &Value::Null)
    );
    assert!(v["note"].as_str().unwrap().contains("transcript"), "{v}");
}

#[test]
fn a_finished_child_that_is_asked_something_more_is_awaited_again() {
    let app = App::new("dr-again", json!({"autoConcurrency": 2}));
    let boss = root(&app);
    let kid = child(&app, &boss, "part", "claude");
    let t = started(&app, &kid);
    turn(&app, &t);
    assert_eq!(awaited(&app, &boss, &kid)["done"], true);
    let other = root(&app);
    let to = format!("/v1/tasks/{kid}/messages");
    let arrived = |n: usize| {
        wait_for(|| {
            let all = app.ok("GET", &to, Value::Null);
            let done = |m: &&Value| m["delivered"] == true;
            (all.as_array().unwrap().iter().filter(done).count() == n).then_some(())
        })
    };
    app.ok("POST", &to, json!({"from": other, "body": "fyi"}));
    arrived(1);
    assert_eq!(app.task(&kid)["status"], "in_testing");
    app.ok("POST", &to, json!({"from": boss, "body": "and the tests?"}));
    arrived(2);
    wait_for(|| (app.task(&kid)["status"] == "in_progress").then_some(()));
    assert_eq!(awaited(&app, &boss, &kid)["done"], false);
    turn(&app, &app.task(&kid));
    assert_eq!(awaited(&app, &boss, &kid)["done"], true);
}

#[test]
fn a_child_that_waits_for_a_sibling_says_so() {
    let app = App::new("dr-blocked", json!({"autoConcurrency": 0}));
    let boss = root(&app);
    let first = child(&app, &boss, "first", "codex");
    let (code, v) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "second", "project": repo(&app), "parentId": boss, "origin": "agent",
               "agent": "codex", "status": "auto", "dependsOn": [first]}),
    );
    assert_eq!(code, 201, "{v}");
    let second = id(&v);
    let set = |status: &str| {
        app.ok(
            "PATCH",
            &format!("/v1/tasks/{first}"),
            json!({"status": status}),
        )
    };
    set("in_testing");
    let v = awaited(&app, &boss, &second);
    assert_eq!(v["done"], false);
    assert_eq!(v["blockedBy"][0]["id"], first.as_str(), "{v}");
    assert_eq!(v["blockedBy"][0]["status"], "in_testing");
    set("merged");
    assert_eq!(awaited(&app, &boss, &second)["blockedBy"], Value::Null);
}

#[test]
fn tasks_and_acp_agents_message_each_other() {
    let cmd = format!("{} acp-stub", bin());
    let app = App::with_env(
        "dr-acpmsg",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_ACP_GOOSE", cmd.as_str())],
    );
    let boss = root(&app);
    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{boss}/acp-delegations"),
        json!({"agent": "goose", "title": "say hi"}),
    );
    assert_eq!(code, 201, "{v}");
    let sid = id(&v);
    let reply = |want: &str| {
        let path = format!("/v1/acp/sessions/{sid}");
        wait_for(|| {
            let v = app.ok("GET", &path, Value::Null);
            v["lastReply"]
                .as_str()
                .is_some_and(|r| r.contains(want))
                .then_some(())
        })
    };
    reply("say hi");
    let to_boss = |text: &str| {
        call(
            &app,
            &sid,
            "send_message",
            json!({"to": boss, "body": text}),
        )
    };
    let v = to_boss("a question");
    assert_eq!(v["isError"], false, "{v}");
    assert_eq!(v["structuredContent"]["from"], sid.as_str());
    let all = app.ok("GET", &format!("/v1/tasks/{boss}/messages"), Value::Null);
    assert_eq!(all[0]["fromTitle"], "goose session", "{all}");
    let v = call(
        &app,
        &boss,
        "send_message",
        json!({"to": sid, "body": "an answer"}),
    );
    assert_eq!(v["isError"], false, "{v}");
    reply("an answer");
    let v = call(
        &app,
        &boss,
        "send_message",
        json!({"to": format!("acp:{sid}"), "body": "one more"}),
    );
    assert_eq!(v["isError"], false, "{v}");
    reply("one more");
    let kid = child(&app, &sid, "part", "codex");
    let v = call(
        &app,
        &kid,
        "send_message",
        json!({"to": sid, "body": "from below"}),
    );
    assert_eq!(v["isError"], false, "{v}");
    reply("from below");
    let (code, v) = app.req(
        "POST",
        "/v1/tasks/nope/messages",
        json!({"from": boss, "body": "x"}),
    );
    assert_eq!(code, 404, "{v}");
}

#[test]
fn a_gemini_without_hooks_that_got_its_prompt_as_an_argument_still_finishes() {
    let app = App::new("dr-gemini", json!({"autoConcurrency": 2}));
    let boss = root(&app);
    let kid = child(&app, &boss, "answer slowly", "gemini");
    let t = wait_for(|| Some(app.task(&kid)).filter(|t| t["termId"].is_string()));
    let term = app.ok(
        "GET",
        &format!("/v1/terms/{}", t["termId"].as_str().unwrap()),
        Value::Null,
    );
    let cmd = common::strs(&term["cmd"]);
    let at = cmd.iter().position(|a| a == "--session-id").unwrap();
    let dir = app.fx.base.join("home/.gemini/tmp/kid");
    std::fs::create_dir_all(dir.join("chats")).unwrap();
    std::fs::write(
        dir.join(".project_root"),
        t["worktreePath"].as_str().unwrap(),
    )
    .unwrap();
    let chat = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/activity/gemini.jsonl"),
    )
    .unwrap();
    std::fs::write(
        dir.join("chats/session-2026-10-29T10-00-9b2c4e1a.jsonl"),
        chat.replace("9b2c4e1a-0000-4000-8000-000000000001", &cmd[at + 1]),
    )
    .unwrap();
    wait_for(|| (app.task(&kid)["status"] == "in_testing").then_some(()));
    let v = awaited(&app, &boss, &kid);
    assert_eq!(v["lastMessage"], "Patched the check.", "{v}");
}

#[test]
fn a_turn_that_ends_after_an_update_of_the_daemon_is_still_noticed() {
    let app = App::new("dr-update", json!({"autoConcurrency": 2}));
    let boss = root(&app);
    let kid = child(&app, &boss, "answer slowly", "agy");
    started(&app, &kid);
    let r = app.ok("POST", "/v1/upgrade", json!({"path": bin(), "force": true}));
    assert_eq!(r["epoch"], 1);
    wait_for(|| common::version(&app.fx.sock).filter(|v| v["epoch"] == 1));
    wait_for(|| (app.task(&kid)["status"] == "in_testing").then_some(()));
}

#[test]
fn an_agent_that_asks_something_at_its_start_has_not_finished() {
    let app = App::new("dr-trust", json!({"autoConcurrency": 2}));
    let boss = root(&app);
    let kid = child(&app, &boss, "asks first", "agy");
    let t = started(&app, &kid);
    let mut ws = app.ws(t["termId"].as_str().unwrap());
    read_until(&mut ws, "Do you trust");
    std::thread::sleep(std::time::Duration::from_secs(8));
    assert_eq!(app.task(&kid)["status"], "in_progress");
    send(&mut ws, "yes\r");
    read_until(&mut ws, "deny permission");
    std::thread::sleep(std::time::Duration::from_secs(8));
    assert_eq!(app.task(&kid)["status"], "in_progress");
    send(&mut ws, "yes\r");
    wait_for(|| (app.task(&kid)["status"] == "in_testing").then_some(()));
}
