#![cfg(target_os = "linux")]
mod common;

use common::{wait, App};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

fn script_ext(app: &App, body: &str, edit: impl Fn(&mut Value)) {
    let src = app.fx.base.join("src-script");
    std::fs::create_dir_all(&src).unwrap();
    let mut m = json!({
        "id": "script", "name": "Script", "version": "0.1.0", "api": 1,
        "runtime": "native", "entry": "run.sh", "capabilities": ["lines.read", "notify"],
        "commands": [{"id": "go", "title": "Go"}],
    });
    edit(&mut m);
    std::fs::write(src.join("overseer-extension.json"), m.to_string()).unwrap();
    let bin = src.join("run.sh");
    std::fs::write(&bin, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", "/v1/extensions/script/enable", Value::Null);
}

fn children(pid: u32) -> Vec<u32> {
    let mut out = vec![];
    for t in std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .flatten()
    {
        if let Ok(c) = std::fs::read_to_string(t.path().join("children")) {
            out.extend(c.split_whitespace().filter_map(|p| p.parse::<u32>().ok()));
        }
    }
    out
}

/// `/proc/<pid>/task/*/children` can miss a child for a moment.
fn all_children(pid: u32, n: usize) -> Vec<u32> {
    let mut kids = vec![];
    wait(|| {
        kids = children(pid);
        kids.len() >= n
    });
    assert_eq!(kids.len(), n, "{kids:?}");
    kids
}

fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|s| !s.rsplit(") ").next().unwrap_or("").starts_with('Z'))
        .unwrap_or(false)
}

#[test]
fn killing_the_daemon_with_kill_9_leaves_no_extension_process() {
    let mut app = App::new("ext-orphan", json!({"autoConcurrency": 0}));
    script_ext(
        &app,
        "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'\nexec sleep 300\n",
        |m| m["events"] = json!([]),
    );
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let pid = app.daemon_pid();
    let child = all_children(pid, 1)[0];
    assert!(alive(child));
    app.crash_and_restart();
    wait(|| !alive(child));
}

#[test]
fn an_event_extension_with_a_slow_steady_rhythm_is_not_respawned_for_every_event() {
    let app = App::with_env(
        "ext-churn",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_EXT_IDLE_MS", "600")],
    );
    script_ext(
        &app,
        "echo s >> \"$OVERSEER_EXT_DATA/starts\"\nwhile read l; do case \"$l\" in *'\"method\":\"initialize\"'*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}';; *shutdown*) exit 0;; esac; done\n",
        |m| m["events"] = json!(["workspace.deleted"]),
    );
    let dir = app.fx.base.join("w");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..8 {
        let w = app.ok(
            "POST",
            "/v1/workspaces",
            json!({"name": format!("w{i}"), "path": dir}),
        );
        let id = w["id"].as_str().unwrap().to_string();
        app.ok("DELETE", &format!("/v1/workspaces/{id}"), Value::Null);
        std::thread::sleep(Duration::from_millis(1000));
    }
    let starts = std::fs::read_to_string(app.fx.state.join("extension-data/script/starts"))
        .unwrap_or_default()
        .lines()
        .count();
    assert!((1..=3).contains(&starts), "{starts} starts for 8 events");
}

#[test]
fn an_extension_hammering_host_lines_is_rate_limited_with_a_clear_error() {
    let app = App::new("ext-rate", json!({"autoConcurrency": 0}));
    script_ext(
        &app,
        "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\ni=0\nwhile [ $i -lt 30 ]; do echo \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":$((100+i)),\\\"method\\\":\\\"host/lines\\\",\\\"params\\\":{}}\"; i=$((i+1)); done\nlimited=0\ni=0\nwhile [ $i -lt 30 ]; do read r; case \"$r\" in *'rate limit'*) limited=$((limited+1));; esac; i=$((i+1)); done\necho \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":2,\\\"result\\\":{\\\"limited\\\":$limited}}\"\n",
        |m| m["events"] = json!([]),
    );
    let v = app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let limited = v["result"]["limited"].as_u64().unwrap();
    assert!(limited >= 15, "{v}");
    assert!(limited < 30, "the first calls go through: {v}");
}

const RATE_SCRIPT: &str = "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\ni=0\nwhile [ $i -lt 30 ]; do echo \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":$((100+i)),\\\"method\\\":\\\"host/lines\\\",\\\"params\\\":{}}\"; i=$((i+1)); done\nlimited=0\ni=0\nwhile [ $i -lt 30 ]; do read r; case \"$r\" in *'rate limit'*) limited=$((limited+1));; esac; i=$((i+1)); done\necho \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":2,\\\"result\\\":{\\\"limited\\\":$limited}}\"\nexit 0\n";

#[test]
fn a_respawned_extension_does_not_get_a_fresh_rate_limit() {
    let app = App::new("ext-rate-respawn", json!({"autoConcurrency": 0}));
    script_ext(&app, RATE_SCRIPT, |m| m["events"] = json!([]));
    let first = app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    assert!(first["result"]["limited"].as_u64().unwrap() < 30);
    std::thread::sleep(Duration::from_millis(300));
    let second = app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    assert_eq!(second["result"]["limited"], 30, "{second}");
}

const FORKING: &str = "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\nsleep 7777 </dev/null &\necho $! > \"$OVERSEER_EXT_DATA/gc\"\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'\nwhile read l; do case \"$l\" in *shutdown*) exit 0;; esac; done\n";

fn grandchild(app: &App) -> u32 {
    std::fs::read_to_string(app.fx.state.join("extension-data/script/gc"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn a_process_the_extension_started_dies_with_it_after_kill_9_and_a_restart() {
    let mut app = App::new("ext-grandchild", json!({"autoConcurrency": 0}));
    script_ext(&app, FORKING, |m| m["events"] = json!([]));
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let gc = grandchild(&app);
    assert!(alive(gc));
    app.crash_and_restart();
    wait(|| !alive(gc));
}

#[test]
fn stopping_an_extension_also_stops_what_it_started_even_if_that_holds_stdout() {
    let app = App::new("ext-grandchild-stop", json!({"autoConcurrency": 0}));
    script_ext(&app, FORKING, |m| m["events"] = json!([]));
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let gc = grandchild(&app);
    app.ok("POST", "/v1/extensions/script/disable", Value::Null);
    wait(|| !alive(gc));
}

fn real_wasmtime() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("wasmtime"))
        .find(|p| p.is_file())
}

fn build_wasm_hello() -> Option<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = root.join("target/wasi-hello");
    let ok = std::process::Command::new(env!("CARGO"))
        .args([
            "build",
            "--offline",
            "--release",
            "--target",
            "wasm32-wasip1",
            "--manifest-path",
        ])
        .arg(root.join("ext/examples/hello/Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .output()
        .ok()?
        .status
        .success();
    ok.then(|| target.join("wasm32-wasip1/release/hello.wasm"))
}

#[test]
fn the_hello_example_runs_sandboxed_under_the_real_wasmtime() {
    let Some(wasmtime) = real_wasmtime() else {
        assert!(
            std::env::var_os("OVERSEER_REQUIRE_WASMTIME").is_none(),
            "OVERSEER_REQUIRE_WASMTIME is set but no wasmtime is on PATH"
        );
        eprintln!("skipped: no wasmtime on PATH");
        return;
    };
    let Some(wasm) = build_wasm_hello() else {
        assert!(
            std::env::var_os("OVERSEER_REQUIRE_WASMTIME").is_none(),
            "OVERSEER_REQUIRE_WASMTIME is set but the wasm build failed"
        );
        eprintln!("skipped: the wasm32-wasip1 target is not installed");
        return;
    };
    let path = format!("{}:/usr/bin:/bin", wasmtime.parent().unwrap().display());
    let app = App::with_env(
        "ext-wasi-real",
        json!({"autoConcurrency": 0}),
        &[("PATH", path.as_str())],
    );
    let src = app.fx.base.join("src-wasi");
    std::fs::create_dir_all(&src).unwrap();
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("ext/examples/hello/overseer-extension.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(manifest).unwrap()).unwrap();
    m["runtime"] = json!("wasi");
    m["entry"] = json!("hello.wasm");
    std::fs::write(src.join("overseer-extension.json"), m.to_string()).unwrap();
    std::fs::copy(wasm, src.join("hello.wasm")).unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let v = app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(v["result"]["greeted"], true);
    let v = app.ok(
        "POST",
        "/v1/extensions/hello/tools/echo",
        json!({"arguments": {"text": "wasi"}}),
    );
    assert_eq!(v["text"], "WASI", "{v}");
    let v = app.ok(
        "POST",
        "/v1/extensions/hello/panels/main/action",
        json!({"action": "add", "inputs": {"note": "sandboxed"}}),
    );
    assert_eq!(v["ui"]["children"][3]["items"], json!(["sandboxed"]));
}

const GRACEFUL: &str = "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'\nwhile read l; do :; done\necho bye > \"$OVERSEER_EXT_DATA/graceful\"\nexit 0\n";

#[test]
fn a_hot_upgrade_lets_an_extension_exit_gracefully_and_kills_only_stragglers() {
    let app = App::new("ext-upgrade", json!({"autoConcurrency": 0}));
    script_ext(&app, GRACEFUL, |m| m["events"] = json!([]));
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let pid = app.daemon_pid();
    let kids = all_children(pid, 1);
    let (code, r) = app.req(
        "POST",
        "/v1/upgrade",
        json!({"path": common::bin(), "force": true}),
    );
    assert_eq!(code, 202, "{r}");
    wait(|| !alive(kids[0]));
    let marker = app.fx.state.join("extension-data/script/graceful");
    assert!(marker.exists(), "extension was killed instead of stopped");
}

fn named_ext(app: &App, id: &str, body: &str, events: Value) {
    let src = app.fx.base.join(format!("src-{id}"));
    std::fs::create_dir_all(&src).unwrap();
    let m = json!({
        "id": id, "name": id, "version": "0.1.0", "api": 1,
        "runtime": "native", "entry": "run.sh", "capabilities": [],
        "commands": [{"id": "go", "title": "Go"}], "events": events,
    });
    std::fs::write(src.join("overseer-extension.json"), m.to_string()).unwrap();
    let bin = src.join("run.sh");
    std::fs::write(&bin, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", &format!("/v1/extensions/{id}/enable"), Value::Null);
}

fn taken_over(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|b| String::from_utf8_lossy(&b).contains("--takeover"))
        .unwrap_or(false)
}

fn lines(app: &App, id: &str, f: &str) -> usize {
    std::fs::read_to_string(app.fx.state.join(format!("extension-data/{id}/{f}")))
        .unwrap_or_default()
        .lines()
        .count()
}

const GRACE: &str = "echo s >> \"$OVERSEER_EXT_DATA/starts\"\nwhile read l; do case \"$l\" in *initialize*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}';; *command/run*) echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}';; esac; done\necho bye >> \"$OVERSEER_EXT_DATA/byes\"\nexit 0\n";
const STUBBORN_NAMED: &str = "trap '' TERM HUP\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'\nwhile :; do sleep 1; done\n";

fn do_upgrade(app: &App) {
    let (code, r) = app.req(
        "POST",
        "/v1/upgrade",
        json!({"path": common::bin(), "force": true}),
    );
    assert_eq!(code, 202, "{r}");
}

#[test]
fn upgrade_a_command_during_the_grace_respawns_an_extension_that_exec_then_kills() {
    let app = App::new("brk-respawn", json!({"autoConcurrency": 0}));
    named_ext(&app, "grace", GRACE, json!([]));
    named_ext(&app, "stub", STUBBORN_NAMED, json!([]));
    app.ok("POST", "/v1/extensions/grace/commands/go", json!({}));
    app.ok("POST", "/v1/extensions/stub/commands/go", json!({}));
    let pid = app.daemon_pid();
    do_upgrade(&app);
    std::thread::sleep(Duration::from_millis(800));
    let (code, r) = app.req("POST", "/v1/extensions/grace/commands/go", json!({}));
    eprintln!(
        "call during grace: {code} {r} taken_over={}",
        taken_over(pid)
    );
    wait(|| taken_over(pid));
    std::thread::sleep(Duration::from_millis(1500));
    let (s, b) = (lines(&app, "grace", "starts"), lines(&app, "grace", "byes"));
    eprintln!("starts={s} byes={b}");
    assert_eq!(
        s, b,
        "an instance started during the grace was killed, not stopped"
    );
}

#[test]
fn upgrade_an_event_during_the_grace_spawns_an_extension_that_exec_then_kills() {
    let app = App::new("brk-event", json!({"autoConcurrency": 0}));
    named_ext(&app, "grace", GRACE, json!(["workspace.deleted"]));
    named_ext(&app, "stub", STUBBORN_NAMED, json!([]));
    app.ok("POST", "/v1/extensions/stub/commands/go", json!({}));
    let dir = app.fx.base.join("w");
    std::fs::create_dir_all(&dir).unwrap();
    let w = app.ok("POST", "/v1/workspaces", json!({"name": "w", "path": dir}));
    let id = w["id"].as_str().unwrap().to_string();
    let pid = app.daemon_pid();
    do_upgrade(&app);
    std::thread::sleep(Duration::from_millis(500));
    let (code, r) = app.req("DELETE", &format!("/v1/workspaces/{id}"), Value::Null);
    eprintln!(
        "delete during grace: {code} {r} taken_over={}",
        taken_over(pid)
    );
    wait(|| taken_over(pid));
    std::thread::sleep(Duration::from_millis(1500));
    let (s, b) = (lines(&app, "grace", "starts"), lines(&app, "grace", "byes"));
    eprintln!("starts={s} byes={b}");
    assert_eq!(
        s, b,
        "an instance started by an event during the grace was killed"
    );
}

#[test]
fn upgrade_an_extension_stuck_in_initialize_delays_the_upgrade_past_the_bound() {
    let app = App::new("brk-init", json!({"autoConcurrency": 0}));
    named_ext(&app, "hang", "sleep 60\n", json!([]));
    named_ext(&app, "grace", GRACE, json!([]));
    app.ok("POST", "/v1/extensions/grace/commands/go", json!({}));
    let sock = app.fx.sock.clone();
    let t = std::thread::spawn(move || {
        let s = std::os::unix::net::UnixStream::connect(sock).unwrap();
        common::exchange(s, "POST", "/v1/extensions/hang/commands/go", "{}", "unix")
    });
    std::thread::sleep(Duration::from_millis(500));
    let pid = app.daemon_pid();
    let start = Instant::now();
    do_upgrade(&app);
    wait(|| taken_over(pid));
    let took = start.elapsed();
    eprintln!("upgrade took {took:?}");
    let _ = t.join();
    assert!(took < Duration::from_secs(5), "upgrade took {took:?}");
}

const SLOW_READER: &str = "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nsleep 1.5\nwhile read l; do :; done\necho bye > \"$OVERSEER_EXT_DATA/graceful\"\nexit 0\n";

#[test]
fn upgrade_a_stop_while_a_large_line_is_being_written_never_closes_stdin() {
    let app = App::new("brk-writer", json!({"autoConcurrency": 0}));
    named_ext(&app, "slow", SLOW_READER, json!([]));
    let sock = app.fx.sock.clone();
    let big = json!({"args": {"x": "y".repeat(300_000)}}).to_string();
    let t = std::thread::spawn(move || {
        let s = std::os::unix::net::UnixStream::connect(sock).unwrap();
        common::exchange(s, "POST", "/v1/extensions/slow/commands/go", &big, "unix")
    });
    std::thread::sleep(Duration::from_millis(600));
    let pid = app.daemon_pid();
    do_upgrade(&app);
    let r = t.join().unwrap();
    eprintln!("pending call: {} {}", r.0, &r.1[..r.1.len().min(120)]);
    wait(|| taken_over(pid));
    assert!(
        app.fx.state.join("extension-data/slow/graceful").exists(),
        "extension never saw EOF and was killed"
    );
}

#[test]
fn a_hot_upgrade_kills_a_stubborn_extension_within_the_bound_while_a_graceful_one_exits_cleanly() {
    let app = App::new("ext-upgrade-mixed", json!({"autoConcurrency": 0}));
    named_ext(&app, "grace", GRACE, json!([]));
    named_ext(&app, "stub", STUBBORN_NAMED, json!([]));
    app.ok("POST", "/v1/extensions/grace/commands/go", json!({}));
    app.ok("POST", "/v1/extensions/stub/commands/go", json!({}));
    let pid = app.daemon_pid();
    let kids = all_children(pid, 2);
    let start = Instant::now();
    do_upgrade(&app);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        kids.iter().any(|k| alive(*k)),
        "the stubborn one must be given time before it is killed"
    );
    wait(|| taken_over(pid));
    assert!(start.elapsed() < Duration::from_secs(6));
    assert!(kids.iter().all(|k| !alive(*k)));
    assert_eq!(lines(&app, "grace", "byes"), 1);
}

#[test]
fn extensions_work_again_after_an_upgrade_that_could_not_exec() {
    let app = App::new("ext-upgrade-fail", json!({"autoConcurrency": 0}));
    named_ext(&app, "grace", GRACE, json!([]));
    app.ok("POST", "/v1/extensions/grace/commands/go", json!({}));
    let wrapper = app.fx.base.join("overseer-wrapper");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *--takeover*) echo x >> \"$0.n\"; [ \"$(wc -l < \"$0.n\")\" -ge 2 ] && chmod -x \"$0\";; esac\nexec {} \"$@\"\n",
        common::bin()
    );
    std::fs::write(&wrapper, script).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, r) = app.req(
        "POST",
        "/v1/upgrade",
        json!({"path": wrapper, "force": true}),
    );
    assert_eq!(code, 202, "{r}");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!taken_over(app.daemon_pid()));
    wait(|| {
        app.req("POST", "/v1/extensions/grace/commands/go", json!({}))
            .0
            == 200
    });
}

fn poke_workspace(app: &App, name: &str) {
    poke_workspace_in(app, name, &app.fx.base.join("w"));
}

fn poke_workspace_in(app: &App, name: &str, dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let w = app.ok("POST", "/v1/workspaces", json!({"name": name, "path": dir}));
    let id = w["id"].as_str().unwrap().to_string();
    app.ok("DELETE", &format!("/v1/workspaces/{id}"), Value::Null);
}

const INIT: &str = "echo s >> \"$OVERSEER_EXT_DATA/starts\"\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\n";

#[test]
fn an_extension_that_dies_on_every_event_is_not_started_for_each_of_them() {
    let app = App::new("ext-diesonevent", json!({"autoConcurrency": 0}));
    named_ext(
        &app,
        "frail",
        &format!("{INIT}read l\nexit 1\n"),
        json!(["workspace.deleted"]),
    );
    for i in 0..20 {
        poke_workspace(&app, &format!("w{i}"));
        std::thread::sleep(Duration::from_millis(150));
    }
    let starts = lines(&app, "frail", "starts");
    assert!((1..=4).contains(&starts), "{starts} starts for 20 events");
    app.ok("POST", "/v1/extensions/frail/disable", Value::Null);
    app.ok("POST", "/v1/extensions/frail/enable", Value::Null);
    poke_workspace(&app, "again");
    wait(|| lines(&app, "frail", "starts") > starts);
}

#[test]
fn an_extension_that_takes_no_events_is_stopped_once_its_queue_is_full() {
    let app = App::with_env(
        "ext-stuck",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_EXT_CALL_MS", "1000")],
    );
    named_ext(
        &app,
        "stuck",
        &format!("{INIT}exec sleep 600\n"),
        json!(["workspace.*"]),
    );
    let deep = (0..7).fold(app.fx.base.clone(), |d, _| d.join("n".repeat(200)));
    for i in 0..180 {
        poke_workspace_in(&app, "w", &deep.join(i.to_string()));
    }
    let pid = app.daemon_pid();
    let kids = all_children(pid, 1);
    std::thread::sleep(Duration::from_millis(1100));
    poke_workspace(&app, "last");
    wait(|| !alive(kids[0]));
}

#[test]
fn an_extension_gets_the_answer_to_its_request_when_events_have_filled_its_queue() {
    let app = App::with_env(
        "ext-hostreply",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_EXT_CALL_MS", "10000")],
    );
    let body = "while read l; do case \"$l\" in *'\"initialize\"'*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}';; *'\"tool/call\"'*) : > \"$OVERSEER_EXT_DATA/in\"; while [ ! -e \"$OVERSEER_EXT_DATA/go\" ]; do sleep 0.05; done; echo '{\"jsonrpc\":\"2.0\",\"id\":77,\"method\":\"host/lines\",\"params\":{}}';; *'\"id\":77'*) echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"text\":\"done\"}}';; esac; done\n";
    script_ext(&app, body, |m| {
        m["events"] = json!(["workspace.*"]);
        m["tools"] =
            json!([{"name": "work", "description": "Works", "inputSchema": {"type": "object"}}]);
    });
    let deep = (0..7).fold(app.fx.base.clone(), |d, _| d.join("n".repeat(200)));
    let data = app.fx.state.join("extension-data/script");
    std::thread::scope(|s| {
        let call = s.spawn(|| app.req("POST", "/v1/extensions/script/tools/work", json!({})));
        wait(|| data.join("in").exists());
        for i in 0..180 {
            poke_workspace_in(&app, "w", &deep.join(i.to_string()));
        }
        std::fs::write(data.join("go"), "").unwrap();
        let (code, v) = call.join().unwrap();
        assert_eq!((code, &v["text"]), (200, &json!("done")), "{v}");
    });
}

fn asks_without_reading(name: &str, times: u32, method: &str, then: &str) -> App {
    let app = App::with_env(
        name,
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_EXT_CALL_MS", "10000")],
    );
    let body = format!(
        "read l\necho '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"api\":1}}}}'\nread l\nm={method}\ni=0\nwhile [ $i -lt {times} ]; do printf '{{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"%s\"}}\\n' \"$m\"; i=$((i+1)); done\n{then}\n"
    );
    script_ext(&app, &body, |m| m["events"] = json!([]));
    app
}

#[test]
fn a_call_ends_even_if_the_extension_never_read_the_answers_to_its_requests() {
    let app = asks_without_reading(
        "ext-unread",
        5000,
        "host/none",
        "echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"text\":\"done\"}}'; while read l; do :; done",
    );
    let (code, v) = app.req("POST", "/v1/extensions/script/commands/go", json!({}));
    assert_eq!((code, &v["result"]["text"]), (200, &json!("done")), "{v}");
}

#[test]
fn the_end_of_an_extension_is_noticed_while_its_child_keeps_the_unread_answers() {
    let app = asks_without_reading(
        "ext-unread-child",
        5000,
        "host/none",
        "exec 3<&0; sleep 7777 <&3 >/dev/null 2>&1 & echo $! > \"$OVERSEER_EXT_DATA/gc\"; exit 0",
    );
    let (code, v) = app.req("POST", "/v1/extensions/script/commands/go", json!({}));
    assert_eq!(code, 502, "{v}");
    let child = grandchild(&app);
    wait(|| !alive(child));
}

#[test]
fn an_extension_that_leaves_too_many_answers_unread_is_stopped_and_its_log_says_why() {
    let app = asks_without_reading(
        "ext-unread-flood",
        12,
        "$(head -c 500000 /dev/zero | tr '\\0' x)",
        "exec sleep 7777",
    );
    let (code, v) = app.req("POST", "/v1/extensions/script/commands/go", json!({}));
    let why = "it does not read the answers to its requests";
    assert_eq!(code, 502, "{v}");
    assert!(v["error"].as_str().unwrap().contains(why), "{v}");
    let log = app.ok("GET", "/v1/extensions/script/log", Value::Null);
    assert!(log["log"].as_str().unwrap().contains(why), "{log}");
}

fn event_threads(app: &App) -> usize {
    std::fs::read_dir(format!("/proc/{}/task", app.daemon_pid()))
        .unwrap()
        .flatten()
        .filter(|t| {
            std::fs::read_to_string(t.path().join("comm"))
                .is_ok_and(|c| c.starts_with("ext-events"))
        })
        .count()
}

#[test]
fn an_extension_deleted_by_hand_leaves_no_thread_behind() {
    let app = App::with_env(
        "ext-gone",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_EXT_CALL_MS", "500")],
    );
    named_ext(
        &app,
        "lost",
        &format!("{INIT}exec cat\n"),
        json!(["workspace.deleted"]),
    );
    wait(|| event_threads(&app) == 1);
    std::fs::remove_dir_all(app.fx.base.join("home/.overseer/extensions/lost")).unwrap();
    wait(|| {
        poke_workspace(&app, "x");
        event_threads(&app) == 0
    });
}

#[test]
fn events_reach_an_extension_whose_manifest_was_unreadable_when_the_daemon_started() {
    let mut app = App::new("ext-latemanifest", json!({"autoConcurrency": 0}));
    named_ext(
        &app,
        "late",
        &format!("{INIT}while read l; do echo e >> \"$OVERSEER_EXT_DATA/events\"; done\n"),
        json!(["workspace.deleted"]),
    );
    let path = app
        .fx
        .base
        .join("home/.overseer/extensions/late/overseer-extension.json");
    let good = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, "{").unwrap();
    app.crash_and_restart();
    poke_workspace(&app, "one");
    std::fs::write(&path, &good).unwrap();
    wait(|| {
        poke_workspace(&app, "two");
        lines(&app, "late", "events") > 0
    });
}

#[test]
fn an_extension_that_fails_once_while_starting_answers_the_next_call() {
    let app = App::new("ext-failsonce", json!({"autoConcurrency": 0}));
    let body = format!("[ -e \"$OVERSEER_EXT_DATA/once\" ] || {{ : > \"$OVERSEER_EXT_DATA/once\"; exit 1; }}\n{INIT}read l\necho '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{}}}}'\nread l\n");
    named_ext(&app, "moody", &body, json!([]));
    let (code, _) = app.req("POST", "/v1/extensions/moody/commands/go", json!({}));
    assert!(code >= 500, "{code}");
    app.ok("POST", "/v1/extensions/moody/commands/go", json!({}));
}

#[test]
fn events_reach_an_extension_again_after_its_manifest_was_unreadable_for_a_moment() {
    let app = App::new("ext-badmanifest", json!({"autoConcurrency": 0}));
    named_ext(
        &app,
        "steady",
        &format!("{INIT}while read l; do echo e >> \"$OVERSEER_EXT_DATA/events\"; done\n"),
        json!(["workspace.deleted"]),
    );
    poke_workspace(&app, "one");
    wait(|| lines(&app, "steady", "events") == 1);
    let path = app
        .fx
        .base
        .join("home/.overseer/extensions/steady/overseer-extension.json");
    let good = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, &good[..good.len() / 2]).unwrap();
    poke_workspace(&app, "two");
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(&path, &good).unwrap();
    poke_workspace(&app, "three");
    wait(|| lines(&app, "steady", "events") == 2);
}

#[test]
fn a_full_log_starts_over_with_the_next_process() {
    let app = App::new("ext-fulllog", json!({"autoConcurrency": 0}));
    named_ext(
        &app,
        "chatty",
        &format!("{INIT}echo fresh >&2\nread l\necho '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{}}}}'\nread l\n"),
        json!([]),
    );
    let log = app.fx.state.join("extension-logs/chatty.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, vec![b'x'; 256 * 1024]).unwrap();
    app.ok("POST", "/v1/extensions/chatty/commands/go", json!({}));
    wait(|| std::fs::read_to_string(&log).is_ok_and(|t| t == "fresh\n"));
}

const ANSWER: &str = "i=$(echo \"$l\" | sed -n 's/.*\"id\":\\([0-9][0-9]*\\).*/\\1/p'); [ -n \"$i\" ] && echo \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":$i,\\\"result\\\":{}}\"";

#[test]
fn a_log_that_fills_up_drops_its_oldest_lines_and_keeps_the_newest() {
    let app = App::new("ext-longlog", json!({"autoConcurrency": 0}));
    let body = format!("{INIT}n=0\nwhile read l; do n=$((n+1)); [ $n = 1 ] && yes 0123456789 | head -n 25000 >&2; echo \"mark $n\" >&2; {ANSWER}; done\n");
    named_ext(&app, "wordy", &body, json!([]));
    let log = app.fx.state.join("extension-logs/wordy.log");
    let read = || std::fs::read_to_string(&log).unwrap_or_default();
    for n in 1..=3 {
        app.ok("POST", "/v1/extensions/wordy/commands/go", json!({}));
        wait(|| read().ends_with(&format!("\nmark {n}\n")));
    }
    let t = read();
    assert!((64 * 1024..=256 * 1024).contains(&t.len()), "{}", t.len());
    assert!(t
        .lines()
        .all(|l| l == "0123456789" || l.starts_with("mark ")));
    assert_eq!(lines(&app, "wordy", "starts"), 1);
}

#[test]
fn an_extension_that_waits_after_dying_on_events_still_answers_the_user() {
    let app = App::new("ext-frailbutused", json!({"autoConcurrency": 0}));
    let body = format!("{INIT}while read l; do case \"$l\" in *workspace.deleted*) exit 1;; esac; {ANSWER}; done\n");
    named_ext(&app, "frail", &body, json!(["workspace.deleted"]));
    for i in 0..6 {
        poke_workspace(&app, &format!("w{i}"));
        std::thread::sleep(Duration::from_millis(150));
    }
    let starts = lines(&app, "frail", "starts");
    assert!((1..=4).contains(&starts), "{starts} starts for 6 events");
    app.ok("POST", "/v1/extensions/frail/commands/go", json!({}));
    assert_eq!(lines(&app, "frail", "starts"), starts + 1);
}

#[test]
fn enabling_again_takes_the_events_of_an_edited_manifest() {
    let app = App::new("ext-newevents", json!({"autoConcurrency": 0}));
    let body =
        format!("{INIT}while read l; do echo \"$l\" >> \"$OVERSEER_EXT_DATA/events\"; done\n");
    named_ext(&app, "curious", &body, json!(["workspace.deleted"]));
    let path = app
        .fx
        .base
        .join("home/.overseer/extensions/curious/overseer-extension.json");
    let got = |kind: &str| {
        let all = std::fs::read_to_string(app.fx.state.join("extension-data/curious/events"));
        all.unwrap_or_default().matches(kind).count()
    };
    poke_workspace(&app, "one");
    wait(|| got("workspace.deleted") == 1);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace("workspace.deleted", "workspace.created"),
    )
    .unwrap();
    app.ok("POST", "/v1/extensions/curious/enable", Value::Null);
    poke_workspace(&app, "two");
    wait(|| got("workspace.created") == 1);
    assert_eq!(got("workspace.deleted"), 1);
}

#[test]
fn enabling_again_follows_events_that_come_and_go_on_one_thread() {
    let app = App::new("ext-noevents", json!({"autoConcurrency": 0}));
    let body = format!("{INIT}while read l; do case \"$l\" in *workspace.deleted*) echo e >> \"$OVERSEER_EXT_DATA/events\";; esac; done\n");
    named_ext(&app, "quiet", &body, json!(["workspace.deleted"]));
    poke_workspace(&app, "one");
    wait(|| lines(&app, "quiet", "events") == 1);
    let path = app
        .fx
        .base
        .join("home/.overseer/extensions/quiet/overseer-extension.json");
    let set = |events: Value| {
        let mut m: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        m["capabilities"] = json!(["events.read"]);
        m["events"] = events;
        std::fs::write(&path, m.to_string()).unwrap();
        app.ok("POST", "/v1/extensions/quiet/enable", Value::Null);
    };
    set(json!([]));
    wait(|| {
        poke_workspace(&app, "two");
        event_threads(&app) == 0
    });
    assert_eq!(lines(&app, "quiet", "events"), 1);
    for _ in 0..5 {
        set(json!(["workspace.deleted"]));
    }
    poke_workspace(&app, "three");
    wait(|| lines(&app, "quiet", "events") == 2);
    assert_eq!(event_threads(&app), 1);
}

#[test]
fn a_line_written_after_the_log_was_deleted_shows_at_once() {
    let app = App::new("ext-dellog", json!({"autoConcurrency": 0}));
    let body =
        format!("{INIT}n=0\nwhile read l; do n=$((n+1)); echo \"mark $n\" >&2; {ANSWER}; done\n");
    named_ext(&app, "tidy", &body, json!([]));
    let shown = || app.ok("GET", "/v1/extensions/tidy/log", Value::Null)["log"].clone();
    app.ok("POST", "/v1/extensions/tidy/commands/go", json!({}));
    wait(|| shown() == "mark 1");
    std::fs::remove_file(app.fx.state.join("extension-logs/tidy.log")).unwrap();
    assert_eq!(shown(), "");
    app.ok("POST", "/v1/extensions/tidy/commands/go", json!({}));
    wait(|| shown() == "mark 2");
    assert_eq!(lines(&app, "tidy", "starts"), 1);
}

#[test]
fn a_child_left_by_an_uninstalled_extension_does_not_bring_its_log_back() {
    let app = App::new("ext-ghostlog", json!({"autoConcurrency": 0}));
    let (go, done) = (app.fx.base.join("go"), app.fx.base.join("done"));
    let child = format!(
        "setsid sh -c 'echo child >&2; while [ ! -e {} ]; do sleep 0.05; done; head -c 300000 /dev/zero >&2; touch {}' </dev/null >/dev/null &\n",
        go.display(),
        done.display()
    );
    let serve = format!("while read l; do echo mark >&2; {ANSWER}; done\n");
    named_ext(&app, "ghost", &format!("{INIT}{child}{serve}"), json!([]));
    let run = || app.ok("POST", "/v1/extensions/ghost/commands/go", json!({}));
    let shown = || app.ok("GET", "/v1/extensions/ghost/log", Value::Null)["log"].to_string();
    run();
    wait(|| shown().contains("child") && shown().contains("mark"));
    app.ok("DELETE", "/v1/extensions/ghost", Value::Null);
    let log = app.fx.state.join("extension-logs/ghost.log");
    assert!(!log.exists());
    std::fs::write(&go, "").unwrap();
    wait(|| done.exists());
    assert!(!log.exists());
    named_ext(&app, "ghost", &format!("{INIT}{serve}"), json!([]));
    run();
    wait(|| shown() == "\"mark\"");
}

#[test]
fn a_child_left_by_the_version_before_writes_nothing_to_the_log_of_the_new_one() {
    for (n, (keep, by_hand)) in [
        (json!(false), false),
        (json!(true), false),
        (Value::Null, true),
    ]
    .into_iter()
    .enumerate()
    {
        let app = App::new(&format!("ext-oldchild{n}"), json!({"autoConcurrency": 0}));
        let (go, done) = (app.fx.base.join("go"), app.fx.base.join("done"));
        let child = format!(
            "setsid sh -c 'echo child >&2; while [ ! -e {} ]; do sleep 0.05; done; echo ghost >&2; head -c 300000 /dev/zero >&2; touch {}' </dev/null >/dev/null &\n",
            go.display(),
            done.display()
        );
        let serve = |word: &str| format!("while read l; do echo {word} >&2; {ANSWER}; done\n");
        let old = serve("before");
        named_ext(&app, "heir", &format!("{INIT}{child}{old}"), json!([]));
        let run = || app.ok("POST", "/v1/extensions/heir/commands/go", json!({}));
        let shown = || app.ok("GET", "/v1/extensions/heir/log", Value::Null)["log"].to_string();
        run();
        wait(|| shown().contains("child") && shown().contains("before"));
        if by_hand {
            std::fs::remove_dir_all(app.fx.base.join("home/.overseer/extensions/heir")).unwrap();
            std::fs::remove_dir_all(app.fx.state.join("extension-data/heir")).unwrap();
        }
        let src = app.fx.base.join("src-heir");
        std::fs::write(
            src.join("run.sh"),
            format!("#!/bin/sh\n{INIT}{}", serve("after")),
        )
        .unwrap();
        let body = json!({"path": src, "replace": !by_hand, "keepData": keep});
        app.ok("POST", "/v1/extensions/install", body);
        app.ok("POST", "/v1/extensions/heir/enable", Value::Null);
        run();
        wait(|| shown().contains("after"));
        std::fs::write(&go, "").unwrap();
        wait(|| done.exists());
        run();
        wait(|| shown().matches("after").count() == 2);
        let log = shown();
        assert!(!log.contains("ghost"), "case {n}: {log}");
        let of_before = log.contains("child") && log.contains("before");
        assert_eq!(of_before, keep == json!(true), "case {n}: {log}");
    }
}

#[test]
fn a_new_process_on_a_nearly_full_log_keeps_the_newest_lines() {
    let app = App::new("ext-nearlyfull", json!({"autoConcurrency": 0}));
    let body = format!("{INIT}echo started >&2\nwhile read l; do {ANSWER}; done\n");
    named_ext(&app, "heir", &body, json!([]));
    let log = app.fx.state.join("extension-logs/heir.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let old: String = (0..32_768).map(|i| format!("{i:07}\n")).collect();
    std::fs::write(&log, &old[..old.len() - 3]).unwrap();
    app.ok("POST", "/v1/extensions/heir/commands/go", json!({}));
    let read = || std::fs::read_to_string(&log).unwrap_or_default();
    wait(|| read().ends_with("started\n"));
    let t = read();
    assert!((100 * 1024..=200 * 1024).contains(&t.len()), "{}", t.len());
    assert!(t.contains("\n0032766\n") && !t.contains("0000001\n"));
    assert_eq!(t.lines().next().unwrap().len(), 7);
}

#[test]
fn terminals_keep_printing_while_an_upgrade_waits_for_a_stubborn_extension() {
    let app = App::new("ext-upgrade-term", json!({"autoConcurrency": 0}));
    named_ext(&app, "stub", STUBBORN_NAMED, json!([]));
    app.ok("POST", "/v1/extensions/stub/commands/go", json!({}));
    let stub = all_children(app.daemon_pid(), 1)[0];
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let script = "read go; echo mark-$go; sleep 30";
    let t = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/sh", "-c", script], "cols": 80, "rows": 24}),
    );
    let tid = t["id"].as_str().unwrap().to_string();
    let mut ws = app.ws(&tid);
    do_upgrade(&app);
    std::thread::sleep(Duration::from_millis(500));
    common::send(&mut ws, "now\r");
    common::read_until(&mut ws, "mark-now");
    assert!(
        alive(stub),
        "the output came only after the extension was stopped"
    );
}
