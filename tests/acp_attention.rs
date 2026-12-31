#![cfg(unix)]
mod common;

use common::{bin, read_events, wait_for, App};
use serde_json::{json, Value};
use std::time::Duration;

const WITHIN: Duration = Duration::from_secs(20);

fn app(tag: &str, flags: &str) -> App {
    let cmd = format!("{} acp-stub {flags}", bin());
    App::with_env(
        tag,
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_ACP_QWEN", cmd.as_str())],
    )
}

fn path(id: &str, tail: &str) -> String {
    format!("/v1/acp/sessions/{id}{tail}")
}

fn state(app: &App, id: &str) -> Value {
    app.ok("GET", &path(id, ""), Value::Null)
}

fn until(app: &App, id: &str, want: &str) -> Value {
    wait_for(|| Some(state(app, id)).filter(|s| s["state"] == want))
}

fn start(app: &App, text: Option<&str>) -> String {
    let mut body = json!({"agent": "qwen", "cwd": app.fx.wt.to_string_lossy()});
    if let Some(t) = text {
        body["text"] = json!(t);
    }
    let v = app.ok("POST", "/v1/acp/sessions", body);
    v["id"].as_str().unwrap().to_string()
}

fn ready(app: &App) -> String {
    let id = start(app, None);
    until(app, &id, "ready");
    id
}

fn events(app: &App, id: &str) -> Vec<Value> {
    app.ok("GET", &path(id, "/events?after=0"), Value::Null)["events"]
        .as_array()
        .unwrap()
        .clone()
}

fn prompt(app: &App, id: &str, text: &str) {
    let (code, v) = app.req("POST", &path(id, "/prompt"), json!({"text": text}));
    assert_eq!(code, 202, "{v}");
}

fn sign_in(app: &App, id: &str) {
    app.ok(
        "POST",
        &path(id, "/authenticate"),
        json!({"methodId": "key"}),
    );
}

fn echoes(app: &App, id: &str, text: &str) -> usize {
    let want = format!("echo: {text}");
    events(app, id)
        .iter()
        .filter(|e| e["update"]["content"]["text"] == want.as_str())
        .count()
}

fn prompts(app: &App, id: &str) -> Vec<String> {
    events(app, id)
        .iter()
        .filter(|e| e["t"] == "prompt")
        .map(|e| e["content"][0]["text"].as_str().unwrap().to_string())
        .collect()
}

fn epoch(app: &App) -> Option<u64> {
    let (code, out) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        app.fx.req("GET", "/v1/version", "")
    }))
    .ok()?;
    (code == 200)
        .then(|| serde_json::from_str::<Value>(&out).ok()?["epoch"].as_u64())
        .flatten()
}

fn upgrade(app: &App) -> Value {
    let (code, v) = app.req("POST", "/v1/upgrade", json!({"path": bin(), "force": true}));
    assert_eq!(code, 202, "{v}");
    v
}

fn board_events(buf: &str, kind: &str) -> Vec<Value> {
    buf.lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["type"] == kind)
        .collect()
}

#[test]
fn a_waiting_agent_is_announced_to_every_app_and_cleared_when_it_is_answered() {
    let app = app("acp-announce", "");
    let (mut s, mut buf) = app.events(WITHIN);
    let id = ready(&app);
    prompt(&app, &id, "perm");
    read_events(&mut s, &mut buf, &["\"needsInput\":true"], WITHIN);
    let row = board_events(&buf, "acp.updated").pop().unwrap()["data"]["session"].clone();
    assert_eq!(row["id"], id.as_str());
    assert_eq!(row["name"], "Qwen Code");
    assert_eq!(row["state"], "busy");
    assert_eq!(row["cwd"].as_str(), app.fx.wt.to_str());
    let live = app.ok("GET", "/v1/acp/sessions?live=1", Value::Null);
    assert_eq!(live[0]["needsInput"], true, "{live}");
    assert!(live[0].get("commands").is_none(), "{live}");

    buf.clear();
    app.ok(
        "POST",
        &path(&id, "/permissions/p1"),
        json!({"optionId": "allow"}),
    );
    read_events(&mut s, &mut buf, &["\"state\":\"ready\""], WITHIN);
    let rows = board_events(&buf, "acp.updated");
    assert!(rows
        .iter()
        .all(|e| e["data"]["session"]["needsInput"] == false));

    buf.clear();
    app.ok("DELETE", &path(&id, ""), Value::Null);
    read_events(&mut s, &mut buf, &["acp.removed"], WITHIN);
    assert_eq!(
        board_events(&buf, "acp.removed")[0]["data"]["id"],
        id.as_str()
    );
}

#[test]
fn a_long_reply_announces_the_session_a_fixed_number_of_times() {
    let app = app("acp-announce-flood", "");
    let id = ready(&app);
    let mut seen = vec![];
    for n in [200, 2000] {
        let (mut s, mut buf) = app.events(WITHIN);
        prompt(&app, &id, &format!("flood {n}"));
        read_events(&mut s, &mut buf, &["\"state\":\"ready\""], WITHIN);
        seen.push(board_events(&buf, "acp.updated").len());
        until(&app, &id, "ready");
    }
    assert_eq!(seen, [2, 2]);
}

#[test]
fn an_upgrade_waits_for_a_running_turn_and_then_stops_the_idle_agent() {
    let app = app("acp-upgrade-busy", "");
    let id = ready(&app);
    prompt(&app, &id, "perm");
    wait_for(|| (state(&app, &id)["needsInput"] == true).then_some(()));
    assert_eq!(upgrade(&app)["waiting"], 1);
    assert_eq!(upgrade(&app)["waiting"], 1);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(epoch(&app), Some(0));
    assert_eq!(state(&app, &id)["state"], "busy");

    app.ok(
        "POST",
        &path(&id, "/permissions/p1"),
        json!({"optionId": "allow"}),
    );
    wait_for(|| epoch(&app).filter(|e| *e == 1));
    let ev = events(&app, &id);
    let end = ev.iter().rev().find(|e| e["t"] == "turn_end").unwrap();
    assert_eq!(end["stopReason"], "end_turn");
    assert_eq!(end["text"], "perm:allow");
    assert_eq!(state(&app, &id)["state"], "stopped");
    prompt(&app, &id, "after");
    wait_for(|| (echoes(&app, &id, "after") == 1).then_some(()));
    assert_eq!(prompts(&app, &id), ["perm", "after"]);
}

#[test]
fn an_upgrade_with_idle_agents_ends_them_says_so_and_leaves_no_zombie() {
    let app = app("acp-upgrade-idle", "");
    let id = ready(&app);
    assert!(upgrade(&app).get("waiting").is_none());
    wait_for(|| epoch(&app).filter(|e| *e == 1));
    assert_eq!(state(&app, &id)["state"], "stopped");
    assert!(events(&app, &id)
        .iter()
        .any(|e| e["t"] == "notice" && e["message"].as_str().unwrap().contains("update")));
    let zombies = std::process::Command::new("ps")
        .args(["-o", "stat=", "--ppid", &app.daemon_pid().to_string()])
        .output()
        .unwrap();
    let zombies = String::from_utf8_lossy(&zombies.stdout).into_owned();
    assert!(!zombies.contains('Z'), "{zombies}");
}

#[test]
fn a_turn_cut_by_a_restart_is_reported_at_once_and_never_sent_again() {
    let mut app = app("acp-cut", "");
    let id = ready(&app);
    prompt(&app, &id, "task hold");
    wait_for(|| {
        events(&app, &id)
            .iter()
            .any(|e| e["update"]["sessionUpdate"] == "tool_call")
            .then_some(())
    });
    app.crash_and_restart();
    let row = wait_for(|| {
        app.ok("GET", "/v1/acp/sessions?live=1", Value::Null)[0]
            .as_object()
            .cloned()
    });
    assert_eq!(row["state"], "stopped");
    assert!(row["turnError"].as_str().unwrap().contains("restarted"));
    let ev = events(&app, &id);
    let end = ev.iter().find(|e| e["t"] == "turn_end").unwrap();
    assert_eq!(end["stopReason"], "interrupted");
    assert_eq!(ev.last().unwrap()["state"], "stopped");

    app.ok("POST", &path(&id, "/resume"), Value::Null);
    until(&app, &id, "ready");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(state(&app, &id)["state"], "ready");
    assert_eq!(prompts(&app, &id), ["task hold"]);
    assert!(events(&app, &id).iter().all(|e| e["t"] != "sent"));
}

#[test]
fn a_message_to_a_stopped_agent_that_needs_sign_in_is_sent_once_after_it() {
    let app = app("acp-late-lock", "--auth-if");
    let id = ready(&app);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    std::fs::write(app.fx.wt.join("stub-auth"), "").unwrap();
    prompt(&app, &id, "keep me");
    let s = until(&app, &id, "auth_required");
    assert_eq!(s["unsent"], "keep me");
    assert_eq!(prompts(&app, &id), ["keep me"]);
    wait_for(|| {
        events(&app, &id)
            .iter()
            .any(|e| e["t"] == "turn_end" && e["unsent"] == true)
            .then_some(())
    });
    sign_in(&app, &id);
    wait_for(|| (echoes(&app, &id, "keep me") == 1).then_some(()));
    let s = until(&app, &id, "ready");
    assert_eq!(s["unsent"], Value::Null);
    assert_eq!(prompts(&app, &id), ["keep me"]);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    std::fs::remove_file(app.fx.wt.join("stub-auth")).unwrap();
    app.ok("POST", &path(&id, "/resume"), Value::Null);
    until(&app, &id, "ready");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(echoes(&app, &id, "keep me"), 1);
}

#[test]
fn a_message_to_an_agent_that_cannot_start_survives_a_restart_and_is_sent_once() {
    let mut app = app("acp-late-die", "--die-if");
    let id = ready(&app);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    std::fs::write(app.fx.wt.join("stub-die"), "").unwrap();
    prompt(&app, &id, "do not lose me");
    until(&app, &id, "failed");
    app.crash_and_restart();
    assert_eq!(state(&app, &id)["unsent"], "do not lose me");
    std::fs::remove_file(app.fx.wt.join("stub-die")).unwrap();
    app.ok("POST", &path(&id, "/resume"), Value::Null);
    wait_for(|| (echoes(&app, &id, "do not lose me") == 1).then_some(()));
    assert_eq!(prompts(&app, &id), ["do not lose me"]);
}

#[test]
fn an_unsent_message_can_be_taken_back_and_is_then_never_sent() {
    let app = app("acp-take-back", "--die-if");
    let id = ready(&app);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    std::fs::write(app.fx.wt.join("stub-die"), "").unwrap();
    prompt(&app, &id, "wrong one");
    until(&app, &id, "failed");
    let v = app.ok("POST", &path(&id, "/cancel"), Value::Null);
    assert_eq!(v["unsent"], "wrong one");
    let again = app.ok("POST", &path(&id, "/cancel"), Value::Null);
    assert!(again.get("unsent").is_none(), "{again}");
    std::fs::remove_file(app.fx.wt.join("stub-die")).unwrap();
    app.ok("POST", &path(&id, "/resume"), Value::Null);
    until(&app, &id, "ready");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(echoes(&app, &id, "wrong one"), 0);
}

#[test]
fn a_new_message_takes_the_unsent_one_along() {
    let app = app("acp-merge", "--die-if");
    let id = ready(&app);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    std::fs::write(app.fx.wt.join("stub-die"), "").unwrap();
    prompt(&app, &id, "first");
    until(&app, &id, "failed");
    std::fs::remove_file(app.fx.wt.join("stub-die")).unwrap();
    prompt(&app, &id, "second");
    wait_for(|| (echoes(&app, &id, "first\nsecond") == 1).then_some(()));
    assert_eq!(prompts(&app, &id), ["first", "second"]);
}

#[test]
fn the_first_message_waits_for_the_sign_in() {
    let app = app("acp-first-auth", "--auth");
    let id = start(&app, Some("kick off"));
    let s = until(&app, &id, "auth_required");
    assert_eq!(s["unsent"], "kick off");
    sign_in(&app, &id);
    wait_for(|| (echoes(&app, &id, "kick off") == 1).then_some(()));
    assert_eq!(prompts(&app, &id), ["kick off"]);
}

#[test]
fn a_prompt_refused_for_sign_in_is_sent_after_it() {
    let app = app("acp-late-prompt", "--auth-on-prompt");
    let id = ready(&app);
    prompt(&app, &id, "hold on");
    until(&app, &id, "auth_required");
    wait_for(|| (state(&app, &id)["unsent"] == "hold on").then_some(()));
    sign_in(&app, &id);
    wait_for(|| (echoes(&app, &id, "hold on") == 1).then_some(()));
    assert_eq!(prompts(&app, &id), ["hold on"]);
}

#[test]
fn an_agent_that_crashes_says_why() {
    let app = app("acp-crash-why", "");
    let id = ready(&app);
    prompt(&app, &id, "crash");
    let s = until(&app, &id, "stopped");
    let why = s["turnError"].as_str().unwrap();
    assert!(why.contains("stub crashed on purpose"), "{s}");
    assert_eq!(s["error"], why);
}

#[test]
fn a_cancel_answers_when_the_agent_stopped_reading() {
    let app = app("acp-deaf", "--deaf");
    let id = ready(&app);
    prompt(&app, &id, &"x".repeat(400_000));
    std::thread::sleep(Duration::from_millis(300));
    let t = std::time::Instant::now();
    app.ok("POST", &path(&id, "/cancel"), Value::Null);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    until(&app, &id, "stopped");
}

fn with(tag: &str, flags: &str, extra: &[(&str, &str)]) -> App {
    let cmd = format!("{} acp-stub {flags}", bin());
    let mut envs = vec![("OVERSEER_ACP_QWEN", cmd.as_str())];
    envs.extend(extra);
    App::with_env(tag, json!({"autoConcurrency": 0}), &envs)
}

#[test]
fn an_agent_with_a_command_still_running_in_the_background_is_not_idle() {
    let app = with("acp-bg", "", &[("OVERSEER_ACP_IDLE_MS", "400")]);
    let id = ready(&app);
    prompt(&app, &id, "background 3");
    wait_for(|| {
        events(&app, &id)
            .iter()
            .any(|e| e["t"] == "turn_end")
            .then_some(())
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(state(&app, &id)["state"], "ready");
    until(&app, &id, "stopped");
}

#[test]
fn an_agent_that_waits_for_a_sign_in_makes_room_for_another_one() {
    let app = with("acp-room", "--auth", &[("OVERSEER_ACP_MAX_LIVE", "1")]);
    let first = start(&app, Some("kept"));
    until(&app, &first, "auth_required");
    let second = start(&app, None);
    until(&app, &second, "auth_required");
    let s = until(&app, &first, "stopped");
    assert_eq!(s["unsent"], "kept", "{s}");
    assert!(events(&app, &first)
        .iter()
        .any(|e| e["t"] == "notice" && e["message"].as_str().unwrap().contains("made room")));
}

fn live(app: &App) -> Vec<Value> {
    let v = app.ok("GET", "/v1/acp/sessions?live=1", Value::Null);
    v.as_array().unwrap().clone()
}

fn count(app: &App, id: &str, kind: &str) -> usize {
    events(app, id).iter().filter(|e| e["t"] == kind).count()
}

fn writable(app: &App, id: &str, on: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::Permissions::from_mode(if on { 0o755 } else { 0o555 });
    std::fs::set_permissions(app.fx.state.join("acp").join(id), mode).unwrap();
}

#[test]
fn a_message_that_stays_stored_as_unsent_never_reaches_the_agent() {
    let mut app = app("acp-disk", "--trickle-load");
    let id = ready(&app);
    prompt(&app, &id, "one");
    wait_for(|| (echoes(&app, &id, "one") == 1).then_some(()));
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    prompt(&app, &id, "run it");
    writable(&app, &id, false);
    let s = wait_for(|| {
        Some(state(&app, &id))
            .filter(|s| s["turnError"].as_str().is_some_and(|e| e.contains("disk")))
    });
    writable(&app, &id, true);
    assert_eq!(s["unsent"], "run it");
    assert_eq!(echoes(&app, &id, "run it"), 0);
    app.crash_and_restart();
    assert_eq!(state(&app, &id)["unsent"], "run it");
    app.ok("POST", &path(&id, "/resume"), Value::Null);
    wait_for(|| (echoes(&app, &id, "run it") == 1).then_some(()));
    app.crash_and_restart();
    assert_eq!(state(&app, &id)["unsent"], Value::Null);
}

#[test]
fn an_agent_that_asks_while_it_starts_waits_for_the_answer() {
    let app = with(
        "acp-ask-first",
        "--ask-first",
        &[("OVERSEER_ACP_INIT_TIMEOUT_MS", "700")],
    );
    let id = start(&app, Some("hello"));
    wait_for(|| (state(&app, &id)["needsInput"] == true).then_some(()));
    std::thread::sleep(Duration::from_millis(1800));
    let s = state(&app, &id);
    assert_eq!(
        (&s["state"], &s["needsInput"]),
        (&json!("starting"), &json!(true))
    );
    let asked = events(&app, &id)
        .into_iter()
        .find(|e| e["t"] == "permission")
        .unwrap();
    let pid = asked["reqId"].as_str().unwrap();
    app.ok(
        "POST",
        &path(&id, &format!("/permissions/{pid}")),
        json!({"optionId": "yes"}),
    );
    wait_for(|| (echoes(&app, &id, "hello") == 1).then_some(()));
}

#[test]
fn a_permission_asked_by_an_agent_that_is_stopped_while_it_starts_does_not_stay_open() {
    let app = app("acp-ask-stop", "--ask-first");
    let id = start(&app, None);
    wait_for(|| (state(&app, &id)["needsInput"] == true).then_some(()));
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    until(&app, &id, "stopped");
    assert_eq!(state(&app, &id)["needsInput"], false);
    assert_eq!(count(&app, &id, "permission_resolved"), 1);
    assert!(upgrade(&app).get("waiting").is_none());
    wait_for(|| epoch(&app).filter(|e| *e == 1));
}

#[test]
fn a_cancelled_prompt_does_not_go_out_after_the_sign_in_it_ran_into() {
    let app = app("acp-late-cancel", "--auth-on-prompt");
    let id = ready(&app);
    prompt(&app, &id, "slow work");
    std::thread::sleep(Duration::from_millis(300));
    app.ok("POST", &path(&id, "/cancel"), Value::Null);
    let s = until(&app, &id, "auth_required");
    assert_eq!(s["unsent"], Value::Null);
    sign_in(&app, &id);
    until(&app, &id, "ready");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count(&app, &id, "sent"), 0);
    let ends = events(&app, &id);
    let end = ends.iter().find(|e| e["t"] == "turn_end").unwrap();
    assert_eq!(end["stopReason"], "cancelled");
}

#[test]
fn a_prompt_the_agent_asked_about_does_not_run_again_after_a_sign_in() {
    let app = app("acp-late-asked", "--auth-on-prompt");
    let id = ready(&app);
    prompt(&app, &id, "perm");
    wait_for(|| (state(&app, &id)["needsInput"] == true).then_some(()));
    app.ok(
        "POST",
        &path(&id, "/permissions/p1"),
        json!({"optionId": "allow"}),
    );
    let s = until(&app, &id, "auth_required");
    assert_eq!(s["unsent"], Value::Null);
    sign_in(&app, &id);
    until(&app, &id, "ready");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count(&app, &id, "permission"), 1);
}

#[test]
fn a_refusal_without_a_way_to_sign_in_says_why_and_is_not_sent_again_by_itself() {
    let cmd = format!("{} acp-stub", bin());
    let app = with(
        "acp-no-methods",
        "--auth-on-prompt-no-methods",
        &[("OVERSEER_ACP_GOOSE", cmd.as_str())],
    );
    let id = ready(&app);
    prompt(&app, &id, "do it");
    let s = wait_for(|| Some(state(&app, &id)).filter(|s| s["turnError"].is_string()));
    assert_eq!(
        (&s["state"], &s["unsent"]),
        (&json!("ready"), &json!("do it"))
    );
    let other = app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": app.fx.wt.to_string_lossy()}),
    );
    let other = other["id"].as_str().unwrap();
    until(&app, other, "ready");
    prompt(&app, other, "perm");
    wait_for(|| (state(&app, other)["needsInput"] == true).then_some(()));
    assert_eq!(upgrade(&app)["waiting"], 1);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count(&app, &id, "sent"), 0);
    let v = app.ok("POST", &path(&id, "/cancel"), Value::Null);
    assert_eq!(v["unsent"], "do it");
}

fn sign_in_outlives(tag: &str, late: bool, restart: impl Fn(&mut App)) {
    let mut app = app(tag, if late { "--auth-on-prompt" } else { "--auth" });
    let id = if late {
        let id = ready(&app);
        prompt(&app, &id, "first");
        id
    } else {
        start(&app, Some("first"))
    };
    until(&app, &id, "auth_required");
    wait_for(|| (state(&app, &id)["unsent"] == "first").then_some(()));
    let asked = live(&app)[0]["ask"].clone();
    assert!(asked.as_i64() > Some(0), "{asked}");
    restart(&mut app);
    let row = wait_for(|| {
        live(&app)
            .into_iter()
            .find(|s| s["state"] == "auth_required")
    });
    assert_eq!(row["id"], id.as_str());
    assert_eq!(row["ask"], asked);
    assert_eq!(state(&app, &id)["unsent"], "first");
    assert_eq!(echoes(&app, &id, "first"), 0);
    assert_eq!(count(&app, &id, "sent"), 0);
    sign_in(&app, &id);
    wait_for(|| (echoes(&app, &id, "first") == 1).then_some(()));
}

fn upgraded(app: &mut App) {
    assert!(upgrade(app).get("waiting").is_none());
    wait_for(|| epoch(app).filter(|e| *e == 1));
}

#[test]
fn an_agent_that_waits_for_a_sign_in_still_does_after_an_upgrade() {
    sign_in_outlives("acp-auth-up", false, upgraded);
}

#[test]
fn a_sign_in_asked_during_a_prompt_is_still_asked_after_an_upgrade() {
    sign_in_outlives("acp-late-up", true, upgraded);
}

#[test]
fn an_agent_that_waits_for_a_sign_in_still_does_after_a_crash() {
    sign_in_outlives("acp-auth-crash", false, App::crash_and_restart);
}

#[test]
fn an_agent_stopped_by_the_user_while_it_waits_for_a_sign_in_stays_stopped() {
    let mut app = app("acp-auth-stop", "--auth");
    let id = start(&app, Some("first"));
    until(&app, &id, "auth_required");
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    app.crash_and_restart();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(state(&app, &id)["state"], "stopped");
}

#[test]
fn an_upgrade_given_up_after_the_wait_is_announced() {
    let app = app("acp-given-up", "");
    let id = ready(&app);
    let copy = app.fx.base.join("newbin");
    std::fs::copy(bin(), &copy).unwrap();
    prompt(&app, &id, "perm");
    wait_for(|| (state(&app, &id)["needsInput"] == true).then_some(()));
    let (mut s, mut buf) = app.events(WITHIN);
    let (_, v) = app.req(
        "POST",
        "/v1/upgrade",
        json!({"path": copy.to_string_lossy(), "force": true}),
    );
    assert_eq!(v["waiting"], 1, "{v}");
    std::fs::remove_file(&copy).unwrap();
    app.ok(
        "POST",
        &path(&id, "/permissions/p1"),
        json!({"optionId": "allow"}),
    );
    read_events(&mut s, &mut buf, &["daemon.upgrade_failed"], WITHIN);
    prompt(&app, &id, "go on");
    wait_for(|| (echoes(&app, &id, "go on") == 1).then_some(()));
}

#[test]
fn a_message_taken_back_while_the_disk_is_full_never_goes_out() {
    let mut app = app("acp-disk-back", "--trickle-load");
    let id = ready(&app);
    prompt(&app, &id, "one");
    wait_for(|| (echoes(&app, &id, "one") == 1).then_some(()));
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    prompt(&app, &id, "delete it all");
    writable(&app, &id, false);
    wait_for(|| state(&app, &id)["turnError"].is_string().then_some(()));
    let v = app.ok("POST", &path(&id, "/cancel"), Value::Null);
    assert_eq!(v["unsent"], "delete it all");
    app.crash_and_restart();
    writable(&app, &id, true);
    assert_eq!(state(&app, &id)["unsent"], Value::Null);
    app.ok("POST", &path(&id, "/resume"), Value::Null);
    until(&app, &id, "ready");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(echoes(&app, &id, "delete it all"), 0);
}

#[test]
fn a_prompt_cancelled_while_the_agent_reads_nothing_does_not_go_out_on_resume() {
    let app = app("acp-deaf-cancel", "--deaf --no-load");
    let id = ready(&app);
    prompt(&app, &id, &"x".repeat(400_000));
    wait_for(|| (state(&app, &id)["state"] == "busy").then_some(()));
    std::thread::sleep(Duration::from_millis(300));
    app.ok("POST", &path(&id, "/cancel"), Value::Null);
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    wait_for(|| (count(&app, &id, "turn_end") == 1).then_some(()));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(state(&app, &id)["unsent"], Value::Null);
    assert_eq!(count(&app, &id, "taken_back"), 1);
    app.ok("POST", &path(&id, "/resume"), Value::Null);
    until(&app, &id, "ready");
    assert_eq!(count(&app, &id, "sent"), 0);
}

#[test]
fn a_message_taken_back_is_not_part_of_what_a_restarted_agent_is_told() {
    let app = app("acp-seed-back", "--die-if --no-load");
    let id = ready(&app);
    prompt(&app, &id, "one");
    wait_for(|| (echoes(&app, &id, "one") == 1).then_some(()));
    until(&app, &id, "ready");
    app.ok("POST", &path(&id, "/stop"), Value::Null);
    let die = app.fx.wt.join("stub-die");
    std::fs::write(&die, "").unwrap();
    prompt(&app, &id, "secret order");
    until(&app, &id, "failed");
    app.ok("POST", &path(&id, "/cancel"), Value::Null);
    std::fs::remove_file(&die).unwrap();
    prompt(&app, &id, "next");
    let told = wait_for(|| {
        events(&app, &id)
            .iter()
            .filter_map(|e| e["update"]["content"]["text"].as_str().map(String::from))
            .find(|t| t.contains("next"))
    });
    assert!(told.contains("User: one"), "{told}");
    assert!(!told.contains("secret order"), "{told}");
}
