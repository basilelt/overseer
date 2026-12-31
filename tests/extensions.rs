mod common;

use common::{wait, App};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn example_bin() -> PathBuf {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(build_example).clone()
}

fn build_example() -> PathBuf {
    let exe = Path::new(env!("CARGO_BIN_EXE_overseer"));
    let p = exe.parent().unwrap().join("examples/hello_extension");
    if !p.is_file() {
        let ok = Command::new(env!("CARGO"))
            .args(["build", "--offline", "--example", "hello_extension"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status()
            .unwrap()
            .success();
        assert!(ok, "cannot build the example extension");
    }
    p
}

fn source(app: &App, name: &str, edit: impl Fn(&mut Value)) -> String {
    let dir = app.fx.base.join(format!("src-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    let manifest =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("ext/examples/hello/overseer-extension.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(manifest).unwrap()).unwrap();
    edit(&mut m);
    std::fs::write(dir.join("overseer-extension.json"), m.to_string()).unwrap();
    std::fs::copy(example_bin(), dir.join("hello")).unwrap();
    dir.to_string_lossy().into_owned()
}

fn installed(app: &App) -> String {
    let src = source(app, "hello", |_| {});
    let v = app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    assert_eq!(v["id"], "hello");
    src
}

fn state_of(app: &App) -> Value {
    app.ok("GET", "/v1/extensions", Value::Null)[0].clone()
}

#[test]
fn no_extension_means_an_empty_list_and_no_tools() {
    let app = App::new("ext-none", json!({"autoConcurrency": 0}));
    assert_eq!(app.ok("GET", "/v1/extensions", Value::Null), json!([]));
    assert_eq!(
        app.ok("GET", "/v1/extensions/tools", Value::Null),
        json!([])
    );
}

#[test]
fn an_installed_extension_stays_off_and_asleep_until_enabled_and_used() {
    let app = App::new("ext-lazy", json!({"autoConcurrency": 0}));
    installed(&app);
    let e = state_of(&app);
    assert_eq!(e["enabled"], false);
    assert_eq!(e["running"], false);
    assert_eq!(
        e["capabilities"],
        json!(["notify", "lines.read", "events.read"])
    );
    let (code, v) = app.req("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("not enabled"));
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let e = state_of(&app);
    assert_eq!(
        (e["enabled"].clone(), e["running"].clone()),
        (json!(true), json!(false))
    );
}

#[test]
fn a_command_runs_in_the_extension_and_can_notify_through_its_capability() {
    let app = App::new("ext-cmd", json!({"autoConcurrency": 0}));
    installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let (mut s, mut buf) = app.events(Duration::from_secs(20));
    let v = app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(v["result"]["greeted"], true);
    common::read_events(
        &mut s,
        &mut buf,
        &["event: extension.notice", "Greetings from"],
        Duration::from_secs(20),
    );
    assert_eq!(state_of(&app)["running"], true);
    let (code, _) = app.req("POST", "/v1/extensions/hello/commands/missing", json!({}));
    assert_eq!(code, 404);
    let (code, _) = app.req("POST", "/v1/extensions/ghost/commands/greet", json!({}));
    assert_eq!(code, 404);
    let (code, _) = app.req("POST", "/v1/extensions/Bad..id/commands/greet", json!({}));
    assert_eq!(code, 400);
}

#[test]
fn a_denied_capability_is_refused_inside_the_extension() {
    let app = App::new("ext-deny", json!({"autoConcurrency": 0}));
    let src = source(&app, "hello", |m| m["capabilities"] = json!([]));
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let (code, v) = app.req("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(code, 502, "{v}");
    assert!(v["error"].as_str().unwrap().contains("not granted"), "{v}");
}

#[test]
fn a_panel_renders_a_validated_tree_and_answers_actions() {
    let app = App::new("ext-panel", json!({"autoConcurrency": 0}));
    installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let v = app.ok("POST", "/v1/extensions/hello/panels/main/render", json!({}));
    assert_eq!(v["ui"]["type"], "stack");
    let v = app.ok(
        "POST",
        "/v1/extensions/hello/panels/main/action",
        json!({"action": "add", "inputs": {"note": "buy milk"}}),
    );
    assert_eq!(v["ui"]["children"][3]["items"], json!(["buy milk"]));
    let (code, _) = app.req("POST", "/v1/extensions/hello/panels/nope/render", json!({}));
    assert_eq!(code, 404);
    let (code, _) = app.req("POST", "/v1/extensions/hello/panels/main/action", json!({}));
    assert_eq!(code, 400);
}

#[test]
fn a_tool_is_listed_for_agents_and_callable() {
    let app = App::new("ext-tool", json!({"autoConcurrency": 0}));
    installed(&app);
    assert_eq!(
        app.ok("GET", "/v1/extensions/tools", Value::Null),
        json!([])
    );
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let tools = app.ok("GET", "/v1/extensions/tools", Value::Null);
    assert_eq!(tools[0]["name"], "ext_hello_echo");
    assert_eq!(tools[0]["inputSchema"]["required"], json!(["text"]));
    let v = app.ok(
        "POST",
        "/v1/extensions/hello/tools/echo",
        json!({"arguments": {"text": "abc"}}),
    );
    assert_eq!(v["text"], "ABC");
}

#[test]
fn matching_events_reach_the_extension_and_start_it_lazily() {
    let app = App::new("ext-events", json!({"autoConcurrency": 0}));
    installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    assert_eq!(state_of(&app)["running"], false);
    let dir = app.fx.base.join("ws");
    std::fs::create_dir_all(&dir).unwrap();
    app.ok("POST", "/v1/workspaces", json!({"name": "w", "path": dir}));
    wait(|| state_of(&app)["running"] == true);
    wait(|| {
        let v = app.ok("POST", "/v1/extensions/hello/panels/main/render", json!({}));
        v["ui"]["children"][1]["text"]
            .as_str()
            .is_some_and(|t| t.contains("1 workspace events"))
    });
}

#[test]
fn a_crashed_extension_fails_that_call_and_restarts_on_the_next() {
    let app = App::new("ext-crash", json!({"autoConcurrency": 0}));
    let src =
        source(
            &app,
            "hello",
            |m| {
                m["commands"] =
                    json!([{"id": "greet", "title": "Greet"}, {"id": "die", "title": "Die"}])
            },
        );
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
    let (code, v) = app.req("POST", "/v1/extensions/hello/commands/die", json!({}));
    assert_eq!(code, 502, "{v}");
    wait(|| state_of(&app)["running"] == false);
    let v = app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(v["result"]["greeted"], true);
}

#[test]
fn disabling_stops_the_process_and_uninstalling_removes_everything() {
    let app = App::new("ext-off", json!({"autoConcurrency": 0}));
    installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(state_of(&app)["running"], true);
    app.ok("POST", "/v1/extensions/hello/disable", Value::Null);
    let e = state_of(&app);
    assert_eq!(
        (e["enabled"].clone(), e["running"].clone()),
        (json!(false), json!(false))
    );
    let (code, _) = app.req("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(code, 409);
    app.ok("DELETE", "/v1/extensions/hello", Value::Null);
    assert_eq!(app.ok("GET", "/v1/extensions", Value::Null), json!([]));
    let (code, _) = app.req("DELETE", "/v1/extensions/hello", Value::Null);
    assert_eq!(code, 404);
}

#[test]
fn enabled_extensions_survive_a_daemon_restart_but_not_new_capabilities() {
    let mut app = App::new("ext-restart", json!({"autoConcurrency": 0}));
    installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    app.crash_and_restart();
    assert_eq!(state_of(&app)["enabled"], true);
    let v = app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(v["result"]["greeted"], true);
    let path = app
        .fx
        .base
        .join("home/.overseer/extensions/hello/overseer-extension.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    m["capabilities"] = json!(["notify"]);
    std::fs::write(path, m.to_string()).unwrap();
    let e = state_of(&app);
    assert_eq!(e["enabled"], false);
    assert_eq!(e["needsApproval"], true);
    let (code, _) = app.req("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(code, 409);
}

#[test]
fn bad_installs_are_refused_with_the_reason() {
    let app = App::new("ext-bad", json!({"autoConcurrency": 0}));
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({}));
    assert_eq!(code, 400, "{v}");
    let (code, _) = app.req(
        "POST",
        "/v1/extensions/install",
        json!({"path": "/nowhere/at/all"}),
    );
    assert_eq!(code, 404);
    let bad = source(&app, "bad", |m| m["api"] = json!(99));
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": bad}));
    assert_eq!(code, 400);
    assert!(v["error"].as_str().unwrap().contains("API"), "{v}");
    let bad = source(&app, "bad2", |m| m["entry"] = json!("../../bin/sh"));
    let (code, _) = app.req("POST", "/v1/extensions/install", json!({"path": bad}));
    assert_eq!(code, 400);
}

#[test]
fn a_broken_extension_on_disk_is_listed_with_its_error_and_cannot_be_enabled() {
    let app = App::new("ext-broken", json!({"autoConcurrency": 0}));
    let dir = app.fx.base.join("home/.overseer/extensions/oops");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("overseer-extension.json"), "{not json").unwrap();
    let e = state_of(&app);
    assert_eq!(e["id"], "oops");
    assert!(e["error"].as_str().unwrap().contains("invalid"));
    let (code, _) = app.req("POST", "/v1/extensions/oops/enable", Value::Null);
    assert_eq!(code, 409);
}

#[test]
fn an_extension_that_never_answers_times_out_and_is_stopped_after_three_strikes() {
    let app = App::with_env(
        "ext-hang",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_EXT_CALL_MS", "300")],
    );
    let dir = app.fx.base.join("src-hang");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("overseer-extension.json"),
        json!({"id": "hang", "name": "Hang", "version": "1", "api": 1, "entry": "run.sh",
               "commands": [{"id": "x", "title": "X"}]})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("run.sh"),
        "#!/bin/sh\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nexec sleep 600\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": dir}));
    app.ok("POST", "/v1/extensions/hang/enable", Value::Null);
    for _ in 0..3 {
        let (code, v) = app.req("POST", "/v1/extensions/hang/commands/x", json!({}));
        assert_eq!(code, 504, "{v}");
    }
    wait(|| state_of(&app)["running"] == false);
    assert!(app.ok("GET", "/v1/version", Value::Null).is_object());
}

#[test]
fn an_extension_that_cannot_start_reports_why() {
    let app = App::new("ext-nostart", json!({"autoConcurrency": 0}));
    let dir = app.fx.base.join("src-nostart");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("overseer-extension.json"),
        json!({"id": "nostart", "name": "No start", "version": "1", "api": 1, "entry": "run",
               "commands": [{"id": "x", "title": "X"}]})
        .to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("run"), "not an executable").unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": dir}));
    app.ok("POST", "/v1/extensions/nostart/enable", Value::Null);
    let (code, v) = app.req("POST", "/v1/extensions/nostart/commands/x", json!({}));
    assert_eq!(code, 500, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("could not be started"),
        "{v}"
    );
}

fn cli(app: &App, args: &[&str]) -> (bool, String, String) {
    let mut c = Command::new(common::bin());
    app.fx.env(&mut c);
    let o = c.args(args).output().unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn the_cli_installs_enables_lists_and_removes_through_the_daemon() {
    let app = App::new("ext-cli", json!({"autoConcurrency": 0}));
    let src = source(&app, "hello", |_| {});
    let (ok, out, err) = cli(&app, &["ext", "check", &src]);
    assert!(ok, "{err}");
    assert!(out.contains("hello 0.1.0 is valid"));
    let (ok, out, err) = cli(&app, &["ext", "install", &src]);
    assert!(ok, "{err}");
    assert!(out.contains("stays off until"));
    let (_, out, _) = cli(&app, &["ext", "list"]);
    assert!(out.contains("hello") && out.contains("off"), "{out}");
    let (ok, out, err) = cli(&app, &["ext", "enable", "hello"]);
    assert!(ok, "{err}");
    assert!(
        out.contains("notify, lines.read, events.read; receives events: workspace.*"),
        "{out}"
    );
    assert_eq!(state_of(&app)["enabled"], true);
    let (_, out, _) = cli(&app, &["ext", "list"]);
    assert!(out.contains("enabled"), "{out}");
    let (ok, _, err) = cli(&app, &["ext", "enable", "ghost"]);
    assert!(!ok);
    assert!(err.contains("no extension ghost"), "{err}");
    let (ok, _, _) = cli(&app, &["ext", "remove", "hello"]);
    assert!(ok);
    assert_eq!(app.ok("GET", "/v1/extensions", Value::Null), json!([]));
    let (ok, _, err) = cli(&app, &["ext", "bogus"]);
    assert!(!ok);
    assert!(err.contains("usage"));
}

#[test]
fn an_extension_tool_is_an_mcp_tool_for_agents() {
    let app = App::new("ext-mcp", json!({"autoConcurrency": 0}));
    installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let (ok, out, err) = cli(&app, &["tool", "ext_hello_echo", r#"{"text":"abc"}"#]);
    assert!(ok, "{err}");
    assert!(out.contains("ABC"), "{out}");
    let mut c = Command::new(common::bin());
    app.fx.env(&mut c);
    use std::io::Write;
    let mut child = c
        .arg("mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"ext_hello_echo") && names.contains(&"list_tasks"),
        "{names:?}"
    );
    let (ok, _, err) = cli(&app, &["tool", "ext_hello_missing", "{}"]);
    assert!(!ok);
    assert!(err.contains("no tool missing"), "{err}");
}

fn wasi_source(app: &App, name: &str, caps: Value) -> String {
    let dir = app.fx.base.join(format!("src-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("overseer-extension.json"),
        json!({"id": name, "name": name, "version": "1", "api": 1, "runtime": "wasi", "entry": "m.wasm",
               "capabilities": caps, "commands": [{"id": "x", "title": "X"}]})
        .to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("m.wasm"), "\0asm").unwrap();
    dir.to_string_lossy().into_owned()
}

#[test]
fn a_wasi_extension_runs_under_wasmtime_with_no_network_unless_granted() {
    let app = App::new("ext-wasi", json!({"autoConcurrency": 0}));
    for (name, caps) in [("sealed", json!([])), ("online", json!(["net"]))] {
        let src = wasi_source(&app, name, caps);
        app.ok("POST", "/v1/extensions/install", json!({"path": src}));
        app.ok(
            "POST",
            &format!("/v1/extensions/{name}/enable"),
            Value::Null,
        );
        let v = app.ok(
            "POST",
            &format!("/v1/extensions/{name}/commands/x"),
            json!({}),
        );
        assert_eq!(v["result"]["sandboxed"], true);
    }
    let argv = |n: &str| {
        std::fs::read_to_string(app.fx.state.join(format!("extension-data/{n}/argv.log"))).unwrap()
    };
    let (sealed, online) = (argv("sealed"), argv("online"));
    assert!(
        sealed.contains("max-memory-size=")
            && sealed.contains("max-memories=")
            && sealed.contains("max-table-elements=")
            && sealed.contains("max-tables=")
            && sealed.contains("::/data")
            && sealed.trim().ends_with("m.wasm"),
        "{sealed}"
    );
    assert!(!sealed.contains("inherit-network"), "{sealed}");
    assert!(online.contains("-S inherit-network"), "{online}");
}

fn sealed(app: &App) -> PathBuf {
    let src = wasi_source(app, "sealed", json!([]));
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", "/v1/extensions/sealed/enable", Value::Null);
    let data = app.fx.state.join("extension-data/sealed");
    std::fs::create_dir_all(&data).unwrap();
    data
}

fn run_sealed(app: &App) -> (u16, Value) {
    app.req("POST", "/v1/extensions/sealed/commands/x", json!({}))
}

#[test]
fn a_sandboxed_extension_over_its_data_limit_starts_again_once_there_is_room() {
    let app = App::new(
        "ext-data-start",
        json!({"autoConcurrency": 0, "extensionDataMib": 1}),
    );
    let data = sealed(&app);
    std::fs::write(data.join("big"), vec![1u8; 2 << 20]).unwrap();
    let (code, v) = run_sealed(&app);
    let why = v["error"].as_str().unwrap();
    assert_eq!(code, 507, "{v}");
    assert!(
        why.contains("more than 1 MiB") && why.contains("extensionDataMib"),
        "{why}"
    );
    std::fs::remove_file(data.join("big")).unwrap();
    assert_eq!(run_sealed(&app).0, 200);
}

#[test]
fn events_do_not_check_a_full_data_folder_again_until_later() {
    let app = App::new(
        "ext-data-events",
        json!({"autoConcurrency": 0, "extensionDataMib": 1}),
    );
    let src = wasi_source(&app, "sealed", json!([]));
    let file = Path::new(&src).join("overseer-extension.json");
    let mut m: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    m["events"] = json!(["workspace.*"]);
    std::fs::write(&file, m.to_string()).unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", "/v1/extensions/sealed/enable", Value::Null);
    let big = app.fx.state.join("extension-data/sealed/big");
    std::fs::create_dir_all(big.parent().unwrap()).unwrap();
    std::fs::write(&big, vec![1u8; 2 << 20]).unwrap();
    let event = |name: &str| {
        let dir = app.fx.base.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        app.ok("POST", "/v1/workspaces", json!({"name": name, "path": dir}));
    };
    let running = || state_of(&app)["running"] == true;
    let (mut s, mut buf) = app.events(Duration::from_secs(20));
    event("a");
    common::read_events(
        &mut s,
        &mut buf,
        &["event: extension.notice", "sealed was stopped"],
        Duration::from_secs(20),
    );
    std::fs::remove_file(&big).unwrap();
    event("b");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!running(), "the event checked the folder again");
    assert_eq!(run_sealed(&app).0, 200);
    assert!(running());
}

#[test]
fn a_sandboxed_extension_that_grows_past_its_data_limit_is_stopped_with_a_notice() {
    let app = App::with_env(
        "ext-data-run",
        json!({"autoConcurrency": 0, "extensionDataMib": 1}),
        &[("OVERSEER_EXT_DATA_CHECK_MS", "100")],
    );
    let data = sealed(&app);
    assert_eq!(run_sealed(&app).0, 200);
    let running = || state_of(&app)["running"] == true;
    assert!(running());
    let (mut s, mut buf) = app.events(Duration::from_secs(20));
    std::fs::write(data.join("big"), vec![1u8; 2 << 20]).unwrap();
    common::read_events(
        &mut s,
        &mut buf,
        &[
            "event: extension.notice",
            "sealed was stopped",
            "more than 1 MiB",
        ],
        Duration::from_secs(20),
    );
    wait(|| !running());
    assert!(data.join("big").is_file());
}

#[test]
fn installing_again_switches_the_extension_off_until_it_is_enabled_again() {
    let app = App::new("ext-reinstall", json!({"autoConcurrency": 0}));
    let src = installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": src, "replace": true}),
    );
    assert_eq!(state_of(&app)["enabled"], false);
}

#[test]
fn reinstalling_keeps_events_flowing_after_it_is_enabled_again() {
    let app = App::new("ext-reinstall-events", json!({"autoConcurrency": 0}));
    let src = installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": src, "replace": true}),
    );
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let dir = app.fx.base.join("ws");
    std::fs::create_dir_all(&dir).unwrap();
    app.ok("POST", "/v1/workspaces", json!({"name": "w", "path": dir}));
    wait(|| state_of(&app)["running"] == true);
}

fn with_data(app: &App) -> PathBuf {
    let dir = app.fx.state.join("extension-data/hello");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("saved.json"), "{}").unwrap();
    dir.join("saved.json")
}

#[test]
fn installing_over_an_existing_id_asks_first_and_changes_nothing_until_confirmed() {
    let app = App::new("ext-replace-ask", json!({"autoConcurrency": 0}));
    let from = installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let saved = with_data(&app);
    let other = source(&app, "other", |m| {
        m["name"] = json!("Other");
        m["version"] = json!("9.0.0");
    });
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": other}));
    assert_eq!(code, 409, "{v}");
    let why = v["error"].as_str().unwrap();
    assert!(
        why.contains("hello is already installed") && why.contains("--replace"),
        "{why}"
    );
    let r = &v["replaces"];
    assert_eq!(r["installed"]["path"], json!(from));
    assert_eq!(r["installed"]["version"], "0.1.0");
    assert_eq!(
        (&r["name"], &r["version"], &r["data"], &r["keepData"]),
        (
            &json!("Other"),
            &json!("9.0.0"),
            &json!(true),
            &json!(false)
        )
    );
    let e = state_of(&app);
    assert_eq!(
        (&e["enabled"], &e["version"]),
        (&json!(true), &json!("0.1.0"))
    );
    assert!(saved.is_file());

    let v = app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": other, "replace": true}),
    );
    assert_eq!(
        (&v["version"], &v["enabled"]),
        (&json!("9.0.0"), &json!(false))
    );
    assert!(!saved.exists(), "another extension starts with no data");
}

#[test]
fn an_upgrade_from_the_same_folder_keeps_the_data() {
    let app = App::new("ext-upgrade-data", json!({"autoConcurrency": 0}));
    installed(&app);
    let saved = with_data(&app);
    let src = source(&app, "hello", |m| {
        m["name"] = json!("Renamed");
        m["version"] = json!("0.2.0");
    });
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": src}));
    assert_eq!((code, &v["replaces"]["keepData"]), (409, &json!(true)));
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": src, "replace": true}),
    );
    assert_eq!(state_of(&app)["version"], "0.2.0");
    assert!(saved.is_file());
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": src, "replace": true, "keepData": false}),
    );
    assert!(!saved.exists());
}

#[test]
fn an_extension_installed_before_its_folder_was_recorded_upgrades_by_name() {
    let app = App::new("ext-upgrade-old", json!({"autoConcurrency": 0}));
    installed(&app);
    let saved = with_data(&app);
    std::fs::remove_file(app.fx.state.join("extension-origins.json")).unwrap();
    let moved = source(&app, "moved", |m| m["version"] = json!("0.2.0"));
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": moved, "replace": true}),
    );
    assert!(saved.is_file());
}

#[test]
fn a_new_version_from_another_folder_can_keep_the_data() {
    let app = App::new("ext-moved-keep", json!({"autoConcurrency": 0}));
    installed(&app);
    let saved = with_data(&app);
    let moved = source(&app, "moved", |_| {});
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": moved, "replace": true, "keepData": true}),
    );
    assert!(saved.is_file());
}

#[test]
fn the_cli_replaces_an_extension_only_when_told_to() {
    let app = App::new("ext-cli-replace", json!({"autoConcurrency": 0}));
    installed(&app);
    let saved = with_data(&app);
    let other = source(&app, "other", |m| m["name"] = json!("Other"));
    let (ok, _, err) = cli(&app, &["ext", "install", &other]);
    assert!(!ok);
    assert!(
        err.contains("replace Hello 0.1.0")
            && err.contains("deleting its data")
            && err.contains("--replace"),
        "{err}"
    );
    assert!(saved.is_file());
    let (ok, _, err) = cli(
        &app,
        &["ext", "install", &other, "--replace", "--keep-data"],
    );
    assert!(ok, "{err}");
    assert_eq!(state_of(&app)["name"], "Other");
    assert!(saved.is_file());
}

#[test]
fn the_ids_of_the_collection_routes_are_reserved() {
    let app = App::new("ext-reserved", json!({"autoConcurrency": 0}));
    for id in ["tools", "install"] {
        let src = source(&app, id, |m| m["id"] = json!(id));
        let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": src}));
        assert_eq!(code, 400, "{v}");
        assert!(v["error"].as_str().unwrap().contains("reserved"));
    }
}

#[test]
fn a_manifest_that_is_not_a_regular_file_is_refused_without_hanging() {
    let app = App::new("ext-fifo", json!({"autoConcurrency": 0}));
    let dir = app.fx.base.join("src-fifo");
    std::fs::create_dir_all(&dir).unwrap();
    assert!(Command::new("mkfifo")
        .arg(dir.join("overseer-extension.json"))
        .status()
        .unwrap()
        .success());
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": dir}));
    assert_eq!(code, 400, "{v}");
}

#[test]
fn disabling_while_calls_are_in_flight_never_leaves_a_process_behind() {
    let app = App::new("ext-race", json!({"autoConcurrency": 0}));
    installed(&app);
    for _ in 0..5 {
        app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
        let calls: Vec<_> = (0..4)
            .map(|_| {
                let sock = app.fx.sock.clone();
                std::thread::spawn(move || {
                    let mut s = std::os::unix::net::UnixStream::connect(sock).unwrap();
                    use std::io::{Read, Write};
                    let body = r#"{"arguments":{"text":"x"}}"#;
                    let _ = write!(s, "POST /v1/extensions/hello/tools/echo HTTP/1.1\r\nHost: u\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let mut out = String::new();
                    let _ = s.read_to_string(&mut out);
                })
            })
            .collect();
        app.ok("POST", "/v1/extensions/hello/disable", Value::Null);
        for c in calls {
            c.join().unwrap();
        }
        assert_eq!(state_of(&app)["running"], false);
    }
}

fn grants_before_events_had_a_capability(app: &App) {
    std::fs::write(
        app.fx.state.join("extensions.json"),
        json!({"enabled": {"hello": {"capabilities": ["lines.read", "notify"]}}}).to_string(),
    )
    .unwrap();
}

#[test]
fn an_extension_that_listens_to_events_waits_for_their_approval() {
    let app = App::new("ext-events-grant", json!({"autoConcurrency": 0}));
    let src = source(&app, "hello", |m| {
        m["capabilities"] = json!(["notify", "lines.read"])
    });
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    grants_before_events_had_a_capability(&app);
    let e = state_of(&app);
    assert_eq!(
        (&e["enabled"], &e["needsApproval"], &e["newAccess"]),
        (&json!(false), &json!(true), &json!(["events.read"]))
    );
    let (code, v) = app.req("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(code, 409, "{v}");
    let why = v["error"].as_str().unwrap();
    assert!(why.contains("also asks for events.read"), "{why}");
    let (_, out, _) = cli(&app, &["ext", "list"]);
    assert!(out.contains("needs approval"), "{out}");
    assert!(out.contains("(new: events.read)"), "{out}");
    assert!(why.contains("receives events (workspace.*)"), "{why}");
    let other = app.fx.base.join("early");
    std::fs::create_dir_all(&other).unwrap();
    app.ok(
        "POST",
        "/v1/workspaces",
        json!({"name": "early", "path": other}),
    );
    let (ok, _, err) = cli(&app, &["ext", "enable", "hello"]);
    assert!(ok, "{err}");
    let dir = app.fx.wt.to_string_lossy().into_owned();
    app.ok("POST", "/v1/workspaces", json!({"name": "w", "path": dir}));
    wait(|| {
        app.ok("POST", "/v1/extensions/hello/panels/main/render", json!({}))["ui"]["children"][1]
            ["text"]
            .as_str()
            .is_some_and(|t| t.contains("1 workspace events"))
    });
}

#[test]
fn approving_a_changed_manifest_restarts_the_extension_with_the_access_that_was_shown() {
    let app = App::new("ext-changed", json!({"autoConcurrency": 0}));
    installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
    let path = app
        .fx
        .base
        .join("home/.overseer/extensions/hello/overseer-extension.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    m["capabilities"] = json!(["notify", "lines.read"]);
    m["events"] = json!([]);
    std::fs::write(&path, m.to_string()).unwrap();
    let (code, v) = app.req(
        "POST",
        "/v1/extensions/hello/enable",
        json!({"capabilities": ["notify", "lines.read", "events.read"]}),
    );
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("has changed"), "{v}");
    app.ok(
        "POST",
        "/v1/extensions/hello/enable",
        json!({"capabilities": ["notify", "lines.read"]}),
    );
    assert_eq!(state_of(&app)["running"], false);
    let dir = app.fx.wt.to_string_lossy().into_owned();
    app.ok("POST", "/v1/workspaces", json!({"name": "w", "path": dir}));
    let v = app.ok("POST", "/v1/extensions/hello/panels/main/render", json!({}));
    let text = v["ui"]["children"][1]["text"].as_str().unwrap();
    assert!(text.contains("0 workspace events"), "{text}");
}

#[test]
fn an_extension_without_events_keeps_its_approval() {
    let app = App::new("ext-no-events", json!({"autoConcurrency": 0}));
    let src = source(&app, "hello", |m| {
        m["capabilities"] = json!(["notify", "lines.read"]);
        m["events"] = json!([]);
    });
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    grants_before_events_had_a_capability(&app);
    let e = state_of(&app);
    assert_eq!(
        (&e["enabled"], &e["needsApproval"], &e["newAccess"]),
        (&json!(true), &json!(false), &json!([]))
    );
    app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
}

#[test]
fn data_left_without_its_extension_is_named_as_such() {
    let app = App::new("ext-left-data", json!({"autoConcurrency": 0}));
    with_data(&app);
    let src = source(&app, "hello", |_| {});
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": src}));
    let why = v["error"].as_str().unwrap();
    assert_eq!((code, &v["replaces"]["installed"]), (409, &Value::Null));
    assert!(
        why.contains("the data of an earlier extension hello") && !why.contains("installed"),
        "{why}"
    );
}

#[test]
fn a_confirmation_only_holds_for_the_id_that_was_shown() {
    let app = App::new("ext-shown-id", json!({"autoConcurrency": 0}));
    let src = installed(&app);
    let body = |id: &str| json!({"path": src, "replace": true, "id": id});
    let (code, v) = app.req("POST", "/v1/extensions/install", body("other"));
    assert_eq!((code, &v["replaces"]["id"]), (409, &json!("hello")));
    app.ok("POST", "/v1/extensions/install", body("hello"));
}

#[test]
fn an_install_that_fails_puts_the_earlier_version_and_its_data_back() {
    let app = App::new("ext-install-fails", json!({"autoConcurrency": 0}));
    installed(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let saved = with_data(&app);
    let origins = app.fx.state.join("extension-origins.json");
    std::fs::remove_file(&origins).unwrap();
    std::fs::create_dir_all(origins.join("x")).unwrap();
    let next = source(&app, "next", |m| m["version"] = json!("9.0.0"));
    let (code, v) = app.req(
        "POST",
        "/v1/extensions/install",
        json!({"path": next, "replace": true, "keepData": false}),
    );
    assert_eq!(code, 500, "{v}");
    let e = state_of(&app);
    assert_eq!(
        (&e["version"], &e["enabled"]),
        (&json!("0.1.0"), &json!(true))
    );
    assert!(saved.is_file());
}

#[test]
fn an_install_that_fails_with_nothing_to_replace_leaves_nothing() {
    let app = App::new("ext-install-fresh", json!({"autoConcurrency": 0}));
    let saved = with_data(&app);
    std::fs::create_dir_all(app.fx.state.join("extension-origins.json/x")).unwrap();
    let src = source(&app, "hello", |_| {});
    let (code, v) = app.req(
        "POST",
        "/v1/extensions/install",
        json!({"path": src, "replace": true, "keepData": false}),
    );
    assert_eq!(code, 500, "{v}");
    assert_eq!(app.ok("GET", "/v1/extensions", Value::Null), json!([]));
    assert!(saved.is_file());
    let left = std::fs::read_dir(app.fx.base.join("home/.overseer/extensions")).unwrap();
    assert_eq!(left.count(), 0);
}

#[test]
fn an_undo_cut_short_is_finished_with_the_data_the_origin_and_the_state() {
    let mut app = App::new("ext-undo-cut", json!({"autoConcurrency": 0}));
    let src = installed(&app);
    let on = app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    assert_eq!(on["enabled"], true);
    let saved = with_data(&app);
    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    let caps = std::fs::read_to_string(app.fx.state.join("extensions.json")).unwrap();
    let caps: Value = serde_json::from_str(&caps).unwrap();
    set_aside(&dir, &src, &caps["enabled"]["hello"]["capabilities"]);
    std::fs::rename(dir.with_file_name(".replaced-hello/version"), &dir).unwrap();
    std::fs::create_dir_all(dir.with_file_name(".installing-hello")).unwrap();
    std::fs::write(app.fx.state.join("extension-origins.json"), "{}").unwrap();
    std::fs::write(app.fx.state.join("extensions.json"), "{}").unwrap();
    app.crash_and_restart();
    let v = state_of(&app);
    assert_eq!(
        (&v["version"], &v["enabled"]),
        (&json!("0.1.0"), &json!(true))
    );
    let from = std::fs::read_to_string(app.fx.state.join("extension-origins.json")).unwrap();
    assert!(from.contains(&src), "{from}");
    assert!(saved.is_file());
    let left = std::fs::read_dir(dir.parent().unwrap()).unwrap();
    assert_eq!(left.count(), 1);
}

/// What an install leaves when it is killed after it moved the version away.
fn set_aside(dir: &Path, src: &str, enabled: &Value) {
    let old = dir.with_file_name(".replaced-hello");
    std::fs::create_dir(&old).unwrap();
    let note = json!({"had": true, "origin": src, "enabled": enabled});
    std::fs::write(old.join("undo.json"), note.to_string()).unwrap();
    std::fs::rename(dir, old.join("version")).unwrap();
}

#[cfg(unix)]
#[test]
fn read_only_data_of_a_replaced_extension_never_comes_back_to_another_one() {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new("ext-readonly-data", json!({"autoConcurrency": 0}));
    let src = installed(&app);
    let list = app.fx.state.join("extension-data");
    let cache = list.join("hello/cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("first"), "x").unwrap();
    std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o555)).unwrap();
    let again = json!({"path": src, "replace": true, "keepData": false});
    app.ok("POST", "/v1/extensions/install", again.clone());
    assert!(!list.join(".replaced-hello").exists());
    let saved = with_data(&app);
    let origins = app.fx.state.join("extension-origins.json");
    std::fs::remove_file(&origins).unwrap();
    std::fs::create_dir_all(origins.join("x")).unwrap();
    let (code, v) = app.req("POST", "/v1/extensions/install", again);
    assert_eq!(code, 500, "{v}");
    assert!(saved.is_file() && !cache.exists());
}

#[test]
fn a_daemon_that_starts_leaves_an_install_that_runs_alone() {
    let mut app = App::new("ext-install-lock", json!({"autoConcurrency": 0}));
    let src = installed(&app);
    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    set_aside(&dir, &src, &Value::Null);
    let lock = std::fs::File::create(app.fx.state.join("extensions.lock")).unwrap();
    lock.lock().unwrap();
    app.crash_and_restart();
    assert!(dir.with_file_name(".replaced-hello/version").exists());
    drop(lock);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !dir.exists() {
        assert!(std::time::Instant::now() < end, "it is settled afterwards");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(state_of(&app)["version"], "0.1.0");
}

/// The daemon runs and an install by another process was killed after it moved everything away.
fn cut_short(app: &App) -> (String, PathBuf) {
    let src = installed(app);
    let saved = with_data(app);
    let list = app.fx.state.join("extension-data");
    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    set_aside(&dir, &src, &Value::Null);
    std::fs::rename(list.join("hello"), list.join(".replaced-hello")).unwrap();
    (src, saved)
}

#[test]
fn an_install_after_one_cut_short_asks_and_clears_as_if_it_had_not_run() {
    let app = App::new("ext-cut-install", json!({"autoConcurrency": 0}));
    let (_, saved) = cut_short(&app);
    let other = source(&app, "other", |m| m["name"] = json!("Other"));
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": other}));
    assert_eq!((code, &v["replaces"]["data"]), (409, &json!(true)), "{v}");
    assert!(saved.is_file());

    let app = App::new("ext-cut-clear", json!({"autoConcurrency": 0}));
    let (src, saved) = cut_short(&app);
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": src, "replace": true, "keepData": false}),
    );
    assert!(!saved.exists());
}

#[test]
fn removing_or_switching_an_extension_after_an_install_cut_short_holds() {
    let mut app = App::new("ext-cut-remove", json!({"autoConcurrency": 0}));
    let (_, saved) = cut_short(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    assert!(saved.is_file());
    app.crash_and_restart();
    assert_eq!(state_of(&app)["enabled"], true);
    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    set_aside(&dir, "/x", &Value::Null);
    app.ok("DELETE", "/v1/extensions/hello", Value::Null);
    app.crash_and_restart();
    assert_eq!(app.ok("GET", "/v1/extensions", Value::Null), json!([]));
    assert!(!saved.exists());
}

#[test]
fn a_version_set_aside_without_its_note_comes_back() {
    let mut app = App::new("ext-no-note", json!({"autoConcurrency": 0}));
    let (_, saved) = cut_short(&app);
    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    let old = dir.with_file_name(".replaced-hello");
    std::fs::write(old.join("undo.json"), "").unwrap();
    let left = app.fx.state.join("extensions.tmp1");
    std::fs::write(&left, "").unwrap();
    app.crash_and_restart();
    assert_eq!(state_of(&app)["version"], "0.1.0");
    assert!(saved.is_file() && !old.exists() && !left.exists());
    std::fs::write(dir.join("version"), "a file of the extension").unwrap();
    std::fs::write(dir.join("undo.json"), "{}").unwrap();
    std::fs::rename(&dir, &old).unwrap();
    app.crash_and_restart();
    assert_eq!(
        state_of(&app)["version"],
        "0.1.0",
        "as an earlier Overseer left it"
    );
    assert!(dir.join("version").is_file());
    std::fs::create_dir(&old).unwrap();
    std::fs::copy(
        dir.join("overseer-extension.json"),
        old.join("overseer-extension.json"),
    )
    .unwrap();
    std::fs::write(old.join("version"), "of the older one").unwrap();
    app.crash_and_restart();
    assert_eq!(state_of(&app)["version"], "0.1.0");
    assert!(dir.is_dir() && !old.exists());
}

#[test]
fn data_set_aside_without_a_note_or_a_version_leaves_no_other_extension_with_it() {
    let mut app = App::new("ext-no-note-data", json!({"autoConcurrency": 0}));
    let (_, saved) = cut_short(&app);
    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    let old = dir.with_file_name(".replaced-hello");
    std::fs::rename(old.join("version"), &dir).unwrap();
    std::fs::write(old.join("undo.json"), "null").unwrap();
    app.crash_and_restart();
    assert_eq!(app.ok("GET", "/v1/extensions", Value::Null), json!([]));
    assert!(saved.is_file() && !old.exists());
    source(&app, "hello", |_| {});
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("undo.json"), "").unwrap();
    std::fs::rename(app.fx.base.join("src-hello"), &dir).unwrap();
    let list = app.fx.state.join("extension-data");
    std::fs::rename(list.join("hello"), list.join(".replaced-hello")).unwrap();
    // The data cannot come back: the undo stops there, and the new version is gone already.
    std::fs::create_dir(list.join("hello")).unwrap();
    let mode = |m| std::os::unix::fs::PermissionsExt::from_mode(m);
    std::fs::set_permissions(&list, mode(0o555)).unwrap();
    app.crash_and_restart();
    std::fs::set_permissions(&list, mode(0o700)).unwrap();
    assert!(!dir.exists());
    let note = std::fs::read_to_string(old.join("undo.json")).unwrap();
    assert_eq!(
        note, r#"{"had":false}"#,
        "the next undo goes on the same way"
    );
    app.crash_and_restart();
    assert!(saved.is_file() && !old.exists());
}

#[test]
fn a_confirmation_only_holds_for_what_was_shown() {
    let app = App::new("ext-shown", json!({"autoConcurrency": 0}));
    installed(&app);
    let next = source(&app, "next", |m| m["version"] = json!("2.0.0"));
    let install = |more: Value| {
        let mut body = json!({"path": next});
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        app.req("POST", "/v1/extensions/install", body)
    };
    let ask = || {
        let (code, v) = install(json!({}));
        assert_eq!(code, 409, "{v}");
        v["replaces"]["shown"].clone()
    };
    let yes = |shown: &Value| install(json!({"replace": true, "id": "hello", "shown": shown}));
    let version = || state_of(&app)["version"].clone();
    let first = ask();
    assert_eq!(ask(), first, "nothing changed");

    std::fs::write(Path::new(&next).join("hello"), "other content").unwrap();
    let (code, v) = yes(&first);
    assert_eq!((code, version()), (409, json!("0.1.0")), "{v}");
    let error = v["error"].as_str().unwrap();
    assert!(error.contains("changed since it was shown"), "{error}");
    let second = v["replaces"]["shown"].clone();
    assert_eq!(second, ask());
    let left = std::fs::read_dir(app.fx.base.join("home/.overseer/extensions")).unwrap();
    assert_eq!(left.count(), 1, "nothing of the refused install");

    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    std::fs::write(dir.join("hello"), "written by the extension itself").unwrap();
    assert_eq!(ask(), second);
    let again = json!({"path": app.fx.base.join("src-hello"), "replace": true, "id": "hello"});
    app.ok("POST", "/v1/extensions/install", again);
    assert_eq!(yes(&second).0, 409, "the same version, installed again");
    let before = ask();
    with_data(&app);
    assert_eq!(yes(&before).0, 409, "it has data now");
    let third = ask();
    assert_eq!(yes(&third).0, 201);
    assert_eq!(version(), "2.0.0");

    std::fs::write(Path::new(&next).join("hello"), "newer").unwrap();
    assert_eq!(
        install(json!({"replace": true, "id": "hello"})).0,
        201,
        "an older app"
    );
    let left = std::fs::read_dir(dir.parent().unwrap()).unwrap();
    assert_eq!(left.count(), 1);
}

#[test]
fn a_confirmation_does_not_install_another_extension_instead() {
    let app = App::new("ext-shown-other", json!({"autoConcurrency": 0}));
    installed(&app);
    let next = source(&app, "next", |m| m["id"] = json!("other"));
    let (code, v) = app.req(
        "POST",
        "/v1/extensions/install",
        json!({"path": next, "replace": true, "id": "hello"}),
    );
    assert_eq!((code, &v["replaces"]), (409, &Value::Null));
    let error = v["error"].as_str().unwrap();
    assert!(
        error.contains("holds the extension other, not hello"),
        "{error}"
    );
    let all = app.ok("GET", "/v1/extensions", Value::Null);
    assert_eq!(all.as_array().unwrap().len(), 1);
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": next, "id": "other"}),
    );
}

#[test]
fn a_pipe_in_an_extension_folder_does_not_hold_up_an_install() {
    let app = App::new("ext-pipe", json!({"autoConcurrency": 0}));
    installed(&app);
    let pipe = |p: PathBuf| assert!(Command::new("mkfifo").arg(p).status().unwrap().success());
    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    pipe(dir.join("p"));
    std::fs::remove_file(dir.join("hello")).unwrap();
    pipe(dir.join("hello"));
    let next = source(&app, "next", |m| m["include"] = json!(["lib"]));
    std::fs::create_dir(Path::new(&next).join("lib")).unwrap();
    pipe(Path::new(&next).join("lib/p"));
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": next}));
    assert_eq!(code, 409, "{v}");
    let shown = &v["replaces"]["shown"];
    let yes = json!({"path": next, "replace": true, "id": "hello", "shown": shown});
    app.ok("POST", "/v1/extensions/install", yes);

    std::fs::remove_file(dir.join("overseer-extension.json")).unwrap();
    pipe(dir.join("overseer-extension.json"));
    let (code, v) = app.req("POST", "/v1/extensions/install", json!({"path": next}));
    assert_eq!(code, 409, "{v}");
    let yes =
        json!({"path": next, "replace": true, "id": "hello", "shown": v["replaces"]["shown"]});
    app.ok("POST", "/v1/extensions/install", yes);

    let bad = source(&app, "bad", |m| m["include"] = json!(["p"]));
    pipe(Path::new(&bad).join("p"));
    let (code, v) = app.req(
        "POST",
        "/v1/extensions/install",
        json!({"path": bad, "replace": true}),
    );
    assert!(code >= 400, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("p is not a file"),
        "{v}"
    );
    assert_eq!(std::fs::read_dir(dir.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn a_confirmation_notices_that_a_file_became_a_program() {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new("ext-shown-mode", json!({"autoConcurrency": 0}));
    installed(&app);
    let next = source(&app, "next", |m| m["include"] = json!(["tool"]));
    let tool = Path::new(&next).join("tool");
    std::fs::write(&tool, "#!/bin/sh").unwrap();
    let (_, v) = app.req("POST", "/v1/extensions/install", json!({"path": next}));
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let yes =
        json!({"path": next, "replace": true, "id": "hello", "shown": v["replaces"]["shown"]});
    assert_eq!(app.req("POST", "/v1/extensions/install", yes).0, 409);
}

#[test]
fn the_cli_asks_again_when_the_folder_changed_since_its_question() {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::io::{Read, Write};
    let app = App::new("ext-cli-again", json!({"autoConcurrency": 0}));
    installed(&app);
    let next = source(&app, "next", |m| m["version"] = json!("2.0.0"));
    let mut plain = Command::new(common::bin());
    app.fx.env(&mut plain);
    let mut c = CommandBuilder::new(common::bin());
    c.env_clear();
    for (k, v) in plain.get_envs() {
        if let Some(v) = v {
            c.env(k, v);
        }
    }
    c.args(["ext", "install", &next]);
    let pty = native_pty_system().openpty(PtySize::default()).unwrap();
    let mut child = pty.slave.spawn_command(c).unwrap();
    drop(pty.slave);
    let mut from = pty.master.try_clone_reader().unwrap();
    let mut to = pty.master.take_writer().unwrap();
    let mut until = |what: &str| {
        let (mut all, mut b) = (String::new(), [0u8; 256]);
        while !all.contains(what) {
            let n = from.read(&mut b).unwrap_or(0);
            assert!(n > 0, "no {what} in {all}");
            all.push_str(&String::from_utf8_lossy(&b[..n]));
        }
        all
    };
    until("[y/N]");
    source(&app, "next", |m| m["version"] = json!("3.0.0"));
    to.write_all(b"y\n").unwrap();
    let second = until("[y/N]");
    assert!(second.contains("changed since the question"), "{second}");
    assert!(second.contains("3.0.0"), "{second}");
    assert_eq!(state_of(&app)["version"], "0.1.0");
    to.write_all(b"y\n").unwrap();
    until("installed hello 3.0.0");
    assert!(child.wait().unwrap().success());
    assert_eq!(state_of(&app)["version"], "3.0.0");
}

#[test]
fn of_two_installs_at_once_the_second_asks() {
    let app = App::new("ext-two-at-once", json!({"autoConcurrency": 0}));
    let from = [
        source(&app, "one", |m| m["name"] = json!("One")),
        source(&app, "two", |m| m["name"] = json!("Two")),
    ];
    for _ in 0..5 {
        let mut codes: Vec<u16> = std::thread::scope(|s| {
            let app = &app;
            let run = |p| {
                move || {
                    app.req("POST", "/v1/extensions/install", json!({"path": p}))
                        .0
                }
            };
            let all = from.each_ref().map(|p| s.spawn(run(p)));
            all.map(|t| t.join().unwrap()).to_vec()
        });
        codes.sort();
        assert_eq!(codes, [201, 409]);
        app.ok("DELETE", "/v1/extensions/hello", Value::Null);
    }
}

#[test]
fn an_install_cut_short_is_undone_when_the_daemon_starts() {
    let mut app = App::new("ext-install-cut", json!({"autoConcurrency": 0}));
    let src = installed(&app);
    let saved = with_data(&app);
    let list = app.fx.state.join("extension-data");
    let dir = app.fx.base.join("home/.overseer/extensions/hello");
    set_aside(&dir, &src, &Value::Null);
    std::fs::rename(list.join("hello"), list.join(".replaced-hello")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    app.crash_and_restart();
    assert_eq!(state_of(&app)["version"], "0.1.0");
    assert!(saved.is_file());
    assert_eq!(std::fs::read_dir(&list).unwrap().count(), 1);
    app.ok(
        "POST",
        "/v1/extensions/install",
        json!({"path": src, "replace": true, "keepData": false}),
    );
    assert!(!saved.exists() && !list.join(".replaced-hello").exists());
}
